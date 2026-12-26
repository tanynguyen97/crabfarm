//! Structured-path, crate-name and remote-safe compiler argument validation.

use crate::paths::valid_component;
use crate::proto::{Arg, JobSpec, PathStyle};
use crate::rustc_args::semantic;
use crate::rustc_args::{ALLOWED_EMIT, SEARCH_KINDS, looks_absolute, parse_flag};

/// Marker for a mapped path; plain arguments are checked for it first.
const MARK: char = '\u{1}';

/// A relative path value that stays below the working directory: no root, no
/// drive, no `..`, every component a plain name.
fn safe_relative(s: &str) -> bool {
    if s.is_empty() || looks_absolute(PathStyle::Windows, s) || looks_absolute(PathStyle::Posix, s)
    {
        return false;
    }
    s.split(['/', '\\'])
        .all(|c| c.is_empty() || c == "." || valid_component(c))
}

/// A path-carrying value: the structured marker alone, or a safe relative path.
fn path_value(v: &str) -> bool {
    v == MARK.to_string() || safe_relative(v)
}

/// Longest crate name accepted (it ends up in file names and log lines).
pub(super) const MAX_CRATE_NAME: usize = 128;

/// rustc's crate-name syntax: letters, digits and `_` (Unicode letters allowed).
fn crate_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.chars().count() <= MAX_CRATE_NAME
        && n.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// The value of `--crate-name` in a job's arguments, in either spelling.
fn args_crate_name(args: &[Arg]) -> Option<&str> {
    let mut found = None;
    let mut i = 0;
    while i < args.len() {
        if let Arg::Plain(a) = &args[i] {
            if a == "--crate-name" {
                if let Some(Arg::Plain(v)) = args.get(i + 1) {
                    found = Some(v.as_str());
                }
                i += 1;
            } else if let Some(v) = a.strip_prefix("--crate-name=") {
                found = Some(v);
            }
        }
        i += 1;
    }
    found
}

/// `JobSpec.crate_name` ends up in logs and status output on this peer, so it
/// has to be what it says it is: a valid crate name that is the one rustc is
/// told to compile (CF-19).
pub(super) fn check_crate_name(spec: &JobSpec) -> Result<(), String> {
    if !crate_name_ok(&spec.crate_name) {
        return Err("job has an invalid crate name".into());
    }
    if args_crate_name(&spec.args) != Some(spec.crate_name.as_str()) {
        return Err("job crate name differs from --crate-name".into());
    }
    Ok(())
}

/// `-C key[=value]` as the classifier treats it (CF-19). The keys are an
/// allow-list (`rustc_args::CODEGEN_REMOTE_OK`); a key that is not on it makes
/// the job local, so a new or dangerous rustc option never runs on a peer by
/// accident (`instrument-coverage`, `profile-*`, `save-temps`, `ar`, `dlltool`,
/// `llvm-args`, `remark`, ... are all outside). `link-arg`/`link-args` are
/// collected into `link_args` and judged once the crate type is known.
fn codegen_ok(value: &str, link_args: &mut Vec<String>) -> Result<(), String> {
    if value.contains(MARK) && value != format!("linker={MARK}") {
        return Err("-C takes a mapped path".into());
    }
    let semantic::Codegen { key, value: val } = semantic::codegen(value);
    let abs =
        |v: &str| looks_absolute(PathStyle::Windows, v) || looks_absolute(PathStyle::Posix, v);
    match key {
        "no-vectorize-loops" | "no-vectorize-slp" if value.contains('=') => {
            Err(format!("-C {key} takes no value"))
        }
        "incremental" => Err("-C incremental".into()),
        "target-cpu" if val == "native" => Err("-C target-cpu=native".into()),
        // Only `linker` is supported among the programs rustc would start: as a
        // bare name or as a structured path the executor resolves itself.
        "linker" => {
            if val == MARK.to_string() || (!val.is_empty() && !val.contains(['/', '\\', MARK])) {
                Ok(())
            } else {
                Err("-C linker is not a bare name or a mapped path".into())
            }
        }
        "extra-filename" | "metadata" => {
            if val.contains(['/', '\\', ':', MARK]) || val.contains("..") {
                Err(format!("-C {key} holds a path"))
            } else {
                Ok(())
            }
        }
        "link-arg" | "link-args" => {
            if val.contains(MARK) || val.starts_with('@') {
                Err(format!("-C {key}"))
            } else {
                link_args.push(val.to_string());
                Ok(())
            }
        }
        _ if !crate::rustc_args::codegen_key_remote_ok(key) => {
            Err(format!("-C {key} is not allowed on a peer"))
        }
        _ if val.contains(MARK) || abs(val) || val.starts_with('@') => {
            Err(format!("-C {key} takes a path"))
        }
        _ => Ok(()),
    }
}

/// `-C link-arg` values of a job, judged by what the crate links. A library
/// (`lib`, `rlib`) is not linked, so rustc never hands the arguments to a
/// linker. A proc macro is a dynamic library that IS linked, here: allowed only
/// from the same host as the submitter (the arguments are meant for that
/// linker) and with no path separator anywhere in them, so nothing can name a
/// file of the submitter's machine or of this one.
fn link_args_ok(link_args: &[String], proc_macro: bool) -> Result<(), String> {
    if !proc_macro || link_args.is_empty() {
        return Ok(());
    }
    if link_args.iter().any(|a| a.contains(['/', '\\'])) {
        return Err("-C link-arg with a path for a proc macro".into());
    }
    Ok(())
}

/// Check the whole argument list. `Ok` means every path-carrying flag holds a
/// structured path (mapped on this peer) or a safe relative path.
///
/// `same_host` is true when this peer's toolchain has the host triple of the
/// submitter's. A proc macro must use that host even without linker options.
pub fn validate_args(args: &[Arg], _same_host: bool) -> Result<(), String> {
    let mut v: Vec<String> = Vec::with_capacity(args.len());
    let mut structured = Vec::with_capacity(args.len());
    for a in args {
        let (text, is_path) = match a {
            Arg::Plain(s) => (s.clone(), false),
            Arg::Path(_) => (MARK.to_string(), true),
            Arg::PrefixedPath { prefix, .. } => (format!("{prefix}{MARK}"), true),
            Arg::RemapFrom { to, .. } => (format!("{MARK}={to}"), true),
        };
        let forged = match a {
            Arg::Plain(s) => s.contains(MARK),
            Arg::PrefixedPath { prefix, .. } => prefix.contains(MARK),
            Arg::RemapFrom { to, .. } => to.contains(MARK),
            Arg::Path(_) => false,
        };
        if forged {
            return Err("argument contains a reserved character".into());
        }
        v.push(text);
        structured.push(is_path);
    }

    let mut input = false;
    let mut crate_types: Vec<String> = Vec::new();
    let mut emits = Vec::new();
    let mut test = false;
    let mut link_args: Vec<String> = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let a = v[i].as_str();
        match a {
            "-vV" | "-V" | "--version" | "-h" | "--help" | "-" => {
                return Err(format!("flag {a}"));
            }
            "--test" => {
                test = true;
                i += 1;
                continue;
            }
            "-g" | "-O" | "-v" | "--verbose" => {
                i += 1;
                continue;
            }
            _ => {}
        }
        if a.starts_with('@') {
            return Err("@argfile".into());
        }
        let tok = parse_flag(&v, i)?;
        if let Some(tok) = tok {
            // A structured argument may only be the value of a flag that maps paths.
            let val = tok.value.as_str();
            match tok.name {
                "--print" | "--explain" | "--sysroot" | "-Z" => {
                    return Err(format!("flag {}", tok.name));
                }
                "--crate-type" => {
                    if val.contains(MARK) {
                        return Err("--crate-type".into());
                    }
                    for t in semantic::crate_types(val) {
                        if !crate_types.iter().any(|kind| kind == t) {
                            crate_types.push(t.to_string());
                        }
                    }
                }
                "--crate-name" => {
                    if !crate_name_ok(val) {
                        return Err("--crate-name".into());
                    }
                }
                "--target" => {
                    if val.is_empty() || semantic::custom_target(val) || val.contains(MARK) {
                        return Err("--target".into());
                    }
                }
                "--out-dir" | "-o" => {
                    if !path_value(val) || val == "-" {
                        return Err(format!("{} is not a mapped path", tok.name));
                    }
                }
                "--extern" => match val.split_once('=') {
                    None => {
                        if val.contains(['/', '\\', MARK]) {
                            return Err("--extern".into());
                        }
                    }
                    Some((left, path)) => {
                        if left.contains(['/', '\\', MARK]) || !path_value(path) {
                            return Err("--extern path is not mapped".into());
                        }
                    }
                },
                "-L" => {
                    let path = match val.split_once('=') {
                        Some((k, p)) if SEARCH_KINDS.contains(&k) => p,
                        _ => val,
                    };
                    if !path_value(path) {
                        return Err("-L path is not mapped".into());
                    }
                }
                "-l" => {
                    if val.contains(['/', '\\', MARK]) {
                        return Err("-l".into());
                    }
                }
                "--emit" => {
                    if tok.value.split(',').any(str::is_empty) {
                        return Err("empty --emit kind".into());
                    }
                    for semantic::Emit { kind, path } in semantic::emits(val) {
                        if !ALLOWED_EMIT.contains(&kind) {
                            return Err(format!("--emit {kind}"));
                        }
                        emits.push(kind.to_string());
                        if path.is_some_and(|p| !path_value(p)) {
                            return Err("--emit path is not mapped".into());
                        }
                    }
                }
                "--remap-path-prefix" => {
                    // FROM is mapped (marker) or free text; TO is free text. Nothing is opened.
                    if val.contains(MARK) && !val.starts_with(&format!("{MARK}=")) {
                        return Err("--remap-path-prefix".into());
                    }
                }
                "-C" => codegen_ok(val, &mut link_args)?,
                _ => {
                    if val.contains(MARK) {
                        return Err(format!("{} takes no path", tok.name));
                    }
                }
            }
            // Each token of the flag must agree with `structured`: a structured
            // argument can only sit in a value position, which the checks above
            // validated through the marker.
            i += tok.original.len();
            continue;
        }
        // Unknown flag: harmless only without a path attached or following.
        if a.starts_with('-') {
            if a.contains(MARK) {
                return Err(format!("unknown flag {a} with a mapped path"));
            }
            if let Some((_, val)) = a.split_once('=')
                && (looks_absolute(PathStyle::Windows, val)
                    || looks_absolute(PathStyle::Posix, val))
            {
                return Err(format!("unknown flag {a} with a path value"));
            }
            if let Some(next) = v.get(i + 1)
                && !next.starts_with('-')
                && (structured[i + 1]
                    || looks_absolute(PathStyle::Windows, next)
                    || looks_absolute(PathStyle::Posix, next))
            {
                return Err(format!("unknown flag {a} followed by a path"));
            }
            i += 1;
            continue;
        }
        // Positional: the crate root, once.
        if input {
            return Err("more than one input".into());
        }
        if !path_value(a) {
            return Err("input is not a mapped path".into());
        }
        input = true;
        i += 1;
    }
    if !input {
        return Err("no input file".into());
    }
    if crate_types.is_empty() {
        crate_types.push("bin".into());
    }
    let metadata_only = !emits.is_empty()
        && emits
            .iter()
            .all(|kind| matches!(kind.as_str(), "metadata" | "dep-info"));
    // The worker is an assist-only compiler.  Do not let the old controlled
    // MSVC-link exception bypass the output policy: a legacy peer can omit
    // `link_profile`, so admission must independently reject executable/test
    // linking. Metadata-only bin/test checks remain valid.
    crate::rustc_args::output_types_ok(&crate_types, test, metadata_only)?;
    let proc_macro = crate_types.iter().any(|t| t == "proc-macro");
    if proc_macro {
        return Err("proc-macro compilation is host-only".into());
    }
    link_args_ok(&link_args, proc_macro)?;
    Ok(())
}
