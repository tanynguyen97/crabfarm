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
#[path = "build_channel/tests.rs"]
mod tests;
