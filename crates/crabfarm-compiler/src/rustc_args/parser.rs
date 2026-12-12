//! Shared rustc flag grammar and remote-safe option allow-lists.

use crate::proto::PathStyle;

pub(crate) const ALLOWED_EMIT: [&str; 3] = ["dep-info", "metadata", "link"];

/// `-C` keys a job may carry to a peer (CF-19): the ones cargo passes for its
/// profiles (`opt-level`, `debuginfo`, `debug-assertions`, `overflow-checks`,
/// `codegen-units`, `panic`, `strip`, `lto`, `embed-bitcode`, `split-debuginfo`,
/// `metadata`, `extra-filename`, `prefer-dynamic` for proc macros) and the
/// code-generation switches users put into `RUSTFLAGS` or target config. Every
/// other key (`instrument-coverage`, `profile-generate`, `save-temps`, `ar`,
/// `dlltool`, `llvm-args`, `remark`, `passes`, ...) keeps the job local. The
/// path-like ones (`linker`, `link-arg(s)`, `incremental`, `target-cpu=native`)
/// have their own rules in the classifier and in `guard`. The vectorization
/// switches accept only their bare spelling (rustc rejects even `key=`).
pub(crate) const CODEGEN_REMOTE_OK: [&str; 25] = [
    "opt-level",
    "debuginfo",
    "debug-assertions",
    "overflow-checks",
    "codegen-units",
    "panic",
    "strip",
    "metadata",
    "extra-filename",
    "lto",
    "embed-bitcode",
    "target-feature",
    "target-cpu",
    "relocation-model",
    "code-model",
    "force-frame-pointers",
    "force-unwind-tables",
    "split-debuginfo",
    "symbol-mangling-version",
    "prefer-dynamic",
    "link-dead-code",
    "linker",
    "linker-flavor",
    "no-vectorize-loops",
    "no-vectorize-slp",
];

/// True when `-C key=...` may run on a peer (see [`CODEGEN_REMOTE_OK`]).
pub(crate) fn codegen_key_remote_ok(key: &str) -> bool {
    CODEGEN_REMOTE_OK.contains(&key)
}
pub(crate) const LINK_CRATE_TYPES: [&str; 4] = ["bin", "dylib", "cdylib", "staticlib"];
pub(crate) const SEARCH_KINDS: [&str; 5] = ["dependency", "crate", "native", "framework", "all"];

/// Long flags that take a value, with the canonical name used for dispatch.
const LONG_VALUE_FLAGS: [(&str, &str); 25] = [
    ("--cfg", "--cfg"),
    ("--check-cfg", "--check-cfg"),
    ("--crate-type", "--crate-type"),
    ("--crate-name", "--crate-name"),
    ("--edition", "--edition"),
    ("--emit", "--emit"),
    ("--error-format", "--error-format"),
    ("--json", "--json"),
    ("--color", "--color"),
    ("--cap-lints", "--cap-lints"),
    ("--target", "--target"),
    ("--out-dir", "--out-dir"),
    ("--extern", "--extern"),
    ("--remap-path-prefix", "--remap-path-prefix"),
    ("--sysroot", "--sysroot"),
    ("--print", "--print"),
    ("--explain", "--explain"),
    ("--codegen", "-C"),
    ("--force-warn", "--force-warn"),
    ("--allow", "-A"),
    ("--warn", "-W"),
    ("--deny", "-D"),
    ("--forbid", "-F"),
    ("--diagnostic-width", "--diagnostic-width"),
    ("--env-set", "--env-set"),
];

/// Short flags that take a value (separate or attached).
const SHORT_VALUE_FLAGS: [&str; 9] = ["-A", "-W", "-D", "-F", "-C", "-L", "-l", "-o", "-Z"];

/// One value-taking flag as written on the command line.
pub(crate) struct Tok {
    /// Canonical name for dispatch (`--codegen` is `-C`).
    pub(crate) name: &'static str,
    pub(crate) value: String,
    /// Text that precedes the value inside the same argument (`--extern=`,
    /// `-L`); empty for the separate form.
    pub(super) lead: String,
    /// The flag argument itself for the separate form.
    pub(super) flag_text: Option<String>,
    /// The original argument texts (for verbatim pass-through).
    pub(crate) original: Vec<String>,
}

pub(crate) fn parse_flag(args: &[String], i: usize) -> Result<Option<Tok>, String> {
    let a = &args[i];
    let separate = |name: &'static str| -> Result<Option<Tok>, String> {
        let v = args
            .get(i + 1)
            .ok_or_else(|| format!("{a} without a value"))?;
        Ok(Some(Tok {
            name,
            value: v.clone(),
            lead: String::new(),
            flag_text: Some(a.clone()),
            original: vec![a.clone(), v.clone()],
        }))
    };
    if a.starts_with("--") {
        if let Some((_, canon)) = LONG_VALUE_FLAGS.iter().find(|(l, _)| l == a) {
            return separate(canon);
        }
        if let Some((flag, value)) = a.split_once('=')
            && let Some((_, canon)) = LONG_VALUE_FLAGS.iter().find(|(l, _)| *l == flag)
        {
            return Ok(Some(Tok {
                name: canon,
                value: value.to_string(),
                lead: format!("{flag}="),
                flag_text: None,
                original: vec![a.clone()],
            }));
        }
        return Ok(None);
    }
    if a.len() >= 2 && a.starts_with('-') && a.is_char_boundary(2) {
        let (head, rest) = a.split_at(2);
        if let Some(canon) = SHORT_VALUE_FLAGS.iter().find(|s| **s == head) {
            if rest.is_empty() {
                return separate(canon);
            }
            return Ok(Some(Tok {
                name: canon,
                value: rest.to_string(),
                lead: head.to_string(),
                flag_text: None,
                original: vec![a.clone()],
            }));
        }
    }
    Ok(None)
}

/// Absolute in the sense of "would not mean the same on another machine".
/// Rooted paths without a drive (`\foo`, `/foo` on a Windows client) count as
/// absolute; they then fail to parse and make the job local.
pub(crate) fn looks_absolute(style: PathStyle, s: &str) -> bool {
    let b = s.as_bytes();
    match style {
        PathStyle::Posix => s.starts_with('/'),
        PathStyle::Windows => {
            s.starts_with('\\')
                || s.starts_with('/')
                || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        }
    }
}

/// Output-sensitive crate eligibility, shared with the untrusted-peer guard.
/// An absent emit list has rustc's default link behavior.
pub(crate) fn output_types_ok(
    types: &[String],
    test: bool,
    metadata_only: bool,
) -> Result<(), String> {
    if types.is_empty() {
        return Err("no effective crate type".into());
    }
    if test || types.iter().any(|kind| kind == "bin") {
        if !metadata_only {
            return Err("binary/test output requires linking".into());
        }
        if types.len() != 1 || !matches!(types[0].as_str(), "bin" | "lib" | "rlib") {
            return Err("unsupported binary/test crate type combination".into());
        }
    } else if let Some(kind) = types
        .iter()
        .find(|kind| !matches!(kind.as_str(), "lib" | "rlib" | "proc-macro"))
    {
        return Err(format!("unsupported crate type {kind}"));
    }
    if types.iter().any(|kind| kind == "proc-macro") && types.len() != 1 {
        return Err("proc-macro mixed with other crate types".into());
    }
    Ok(())
}
