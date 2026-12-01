//! Conservative release-channel classification shared with the build script.
pub fn classify(version: &str, tags: Option<&str>, status: Option<&str>) -> &'static str {
    if !version.contains('-')
        && status == Some("")
        && tags.is_some_and(|tags| tags.lines().any(|tag| tag == format!("v{version}")))
    {
        "stable"
    } else {
        "dev"
    }
}

#[cfg(test)]
mod tests {
    use super::classify;

    #[test]
    fn optimized_untagged_checkout_is_still_dev() {
        assert_eq!(classify("1.0.1", Some(""), Some("")), "dev");
    }

    #[test]
    fn only_matching_stable_tag_and_clean_checkout_are_stable() {
        assert_eq!(classify("1.0.1", Some("v1.0.1\n"), Some("")), "stable");
        assert_eq!(
            classify("1.0.1", Some("other\nv1.0.1\n"), Some("")),
            "stable"
        );
        for (version, tags, status) in [
            ("1.0.1", Some("v1.0.0\n"), Some("")),
            ("1.0.1", Some(""), Some("")),
            ("1.0.1", Some("v1.0.1\n"), Some(" M ui/src/main.rs\n")),
            ("1.0.1", Some("v1.0.1\n"), Some("?? new.rs\n")),
            ("1.0.1", Some("v1.0.1\n"), Some("M  Cargo.toml\n")),
            ("1.0.1-rc.1", Some("v1.0.1-rc.1\n"), Some("")),
            ("1.0.1", None, Some("")),
            ("1.0.1", Some("v1.0.1\n"), None),
        ] {
            assert_eq!(classify(version, tags, status), "dev");
        }
    }
}
