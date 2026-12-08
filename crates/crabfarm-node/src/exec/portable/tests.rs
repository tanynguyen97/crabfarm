use super::*;

#[test]
fn dep_info_preserves_escaped_spaces_drive_colons_and_environment_comments() {
    let portable = Portable {
        client: PathStyle::Windows,
        primary: Some((r"src\lib.rs".into(), "src/lib.rs".into())),
        cfg: Default::default(),
    };
    let input = "C:\\work\\out\\fixture.d: src/lib.rs src/sub\\ folder/helper.rs\n\nsrc/lib.rs:\nsrc/sub\\ folder/helper.rs:\n# env-dep:VALUE=literal/with/slashes\n";
    let expected = "C:\\work\\out\\fixture.d: src\\lib.rs src\\sub\\ folder\\helper.rs\n\nsrc\\lib.rs:\nsrc\\sub\\ folder\\helper.rs:\n# env-dep:VALUE=literal/with/slashes\n";
    assert_eq!(portable.dep_info(input), expected);
    assert_eq!(portable.dep_info("src/lib.rs"), r"src\lib.rs");
}

#[test]
fn ordinary_uses_of_the_word_include_do_not_reject_cross_style_sources() {
    let portable = Portable {
        client: PathStyle::Windows,
        primary: None,
        cfg: Default::default(),
    };
    for input in [
        b"//! The API can include this behavior".as_slice(),
        b"// include!(\"not-code.rs\")",
        b"const MESSAGE: &str = \"include! is documented here\";",
        b"fn includes() {}",
        b"builder.include(\"native\");",
        b"include!(\"bindings_zstd.rs\")",
        b"#[cfg(feature = \"bindgen\")] include!(concat!(env!(\"OUT_DIR\"), \"/bindings.rs\"));",
        b"/* outer /* include!(\"nested/file.rs\") */ inner */",
        b"const TEXT: &str = r###\"include!(\"nested/file.rs\")\"###;",
        b"include_str!(\"x.txt\")",
    ] {
        assert!(portable.validate_source(input).is_ok(), "{input:?}");
    }
    for input in [
        b"include!(\"nested/x.rs\")".as_slice(),
        b"use std::include as imported;",
        b"r#include!(\"nested/x.rs\")",
        b"macro_rules! m { () => { include!($path) }; }",
        b"include!(\"bindings.txt\")",
        b"macro_rules! m { () => { #[cfg(feature = \"other\")] include!($path); }; }",
    ] {
        assert!(portable.validate_source(input).is_err());
    }
    assert!(is_rust_source("/src/FILE.RS"));
    assert!(!is_rust_source("/src/data.txt"));
}

#[test]
fn enabled_and_unknown_inclusion_cfgs_still_fall_back() {
    let portable = Portable {
        client: PathStyle::Windows,
        primary: None,
        cfg: ["feature = \"bindgen\"".into()].into(),
    };
    for input in [
        b"#[cfg(feature = \"bindgen\")] include!(concat!(env!(\"OUT_DIR\"), \"/bindings.rs\"));"
            .as_slice(),
        b"#[cfg(feature = r\"bindgen\")] include!(\"nested/file.rs\");",
        b"#[cfg(target_os = \"windows\")] include!(\"nested/file.rs\");",
        b"#[cfg(not(feature = \"other\"))] include!(\"nested/file.rs\");",
    ] {
        assert!(portable.validate_source(input).is_err());
    }
}

#[test]
fn cross_style_refusal_messages_are_a_closed_set() {
    assert!(CrossStyleRefusal::from_message("private source or environment contents").is_none());
    assert!(matches!(
        CrossStyleRefusal::from_message(&CrossStyleRefusal::SourceInclusion.to_string()),
        Some(CrossStyleRefusal::SourceInclusion)
    ));
}
