//! Shared artifact notification policy and Cargo filename handling.

/// Metadata and dep-info can be delivered before code generation finishes.
pub fn is_early_emit(emit: &str) -> bool {
    matches!(emit, "metadata" | "dep-info")
}

/// `-C extra-filename=X` in any of the spellings Cargo and users write.
pub fn extra_filename(args: &[String]) -> String {
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let value = if a == "-C" || a == "--codegen" {
            args.get(i + 1).map(|s| s.as_str())
        } else if let Some(v) = a.strip_prefix("--codegen=") {
            Some(v)
        } else {
            a.strip_prefix("-C")
        };
        if let Some(v) = value
            && let Some(x) = v.strip_prefix("extra-filename=")
        {
            return x.to_string();
        }
        i += 1;
    }
    String::new()
}
