//! Conservative invocation classification and expected artifact planning.

use super::parser::{
    ALLOWED_EMIT, LINK_CRATE_TYPES, SEARCH_KINDS, Tok, codegen_key_remote_ok, looks_absolute,
    parse_flag,
};
use super::semantic;
use super::{ArtifactPlan, ClassifyOptions, LocalClassification, RemoteCandidate};
use crate::proto::LocalReason;
use crate::proto::{Arg, ClientPath, PathStyle};

struct Ctx<'a> {
    style: PathStyle,
    cwd: ClientPath,
    opts: &'a ClassifyOptions<'a>,
}

impl Ctx<'_> {
    /// Resolve a path argument to an absolute client path; relative values
    /// are joined to the client cwd.
    fn resolve(&self, s: &str) -> Result<ClientPath, String> {
        if s.is_empty() {
            return Err("empty path argument".into());
        }
        let parsed = if looks_absolute(self.style, s) {
            ClientPath::parse(self.style, s)
        } else {
            self.join(&self.cwd, s)
        };
        parsed.ok_or_else(|| "path argument is not a plain absolute path".to_string())
    }

    fn join(&self, dir: &ClientPath, rel: &str) -> Option<ClientPath> {
        let sep = if self.style == PathStyle::Windows {
            '\\'
        } else {
            '/'
        };
        ClientPath::parse(self.style, &format!("{}{sep}{rel}", dir.path))
    }

    /// Build the argument for a path value: absolute values become structured
    /// paths, relative ones stay as written. `kind_prefix` is e.g. `dependency=`.
    fn path_arg(
        &self,
        tok: &Tok,
        kind_prefix: &str,
        path_str: &str,
    ) -> Result<(Arg, ClientPath), String> {
        let cp = self.resolve(path_str)?;
        let prefix = format!("{}{kind_prefix}", tok.lead);
        let arg = if looks_absolute(self.style, path_str) {
            if prefix.is_empty() {
                Arg::Path(cp.clone())
            } else {
                Arg::PrefixedPath {
                    prefix,
                    path: cp.clone(),
                }
            }
        } else {
            Arg::Plain(format!("{prefix}{path_str}"))
        };
        Ok((arg, cp))
    }
}

fn push_flag_and(out: &mut Vec<Arg>, tok: &Tok, value_arg: Arg) {
    if let Some(f) = &tok.flag_text {
        out.push(Arg::Plain(f.clone()));
    }
    out.push(value_arg);
}

fn push_original(out: &mut Vec<Arg>, tok: &Tok) {
    out.extend(tok.original.iter().cloned().map(Arg::Plain));
}

pub(super) fn classify_inner(
    args: &[String],
    opts: &ClassifyOptions,
) -> Result<RemoteCandidate, LocalClassification> {
    let cwd_str = opts.cwd.to_str().ok_or("cwd is not UTF-8")?;
    let cwd = ClientPath::parse(opts.style, cwd_str)
        .ok_or("cwd is not an absolute path of the client style")?;
    let cx = Ctx {
        style: opts.style,
        cwd,
        opts,
    };

    let mut out: Vec<Arg> = Vec::with_capacity(args.len() + 2);
    let mut crate_name: Option<String> = None;
    let mut crate_types: Vec<String> = Vec::new();
    let mut is_test = false;
    let mut target: Option<String> = None;
    let mut input: Option<ClientPath> = None;
    let mut out_dir: Option<ClientPath> = None;
    let mut externs = Vec::new();
    let mut search_dirs = Vec::new();
    let mut link_libs = Vec::new();
    let mut emits: Vec<String> = Vec::new();
    let mut emit_paths: Vec<(String, ClientPath)> = Vec::new();
    let mut o_path: Option<ClientPath> = None;
    let mut extra = String::new();
    let mut link_arg_values: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-vV" | "-V" | "--version" | "-h" | "--help" => {
                return Err("version or help query".into());
            }
            "--test" => {
                is_test = true;
                out.push(Arg::Plain(a.clone()));
                i += 1;
                continue;
            }
            "-" => return Err("input from stdin".into()),
            "-g" | "-O" | "-v" | "--verbose" => {
                out.push(Arg::Plain(a.clone()));
                i += 1;
                continue;
            }
            _ => {}
        }
        if a.starts_with('@') {
            return Err("unexpanded @argfile".into());
        }

        if let Some(tok) = parse_flag(args, i)? {
            i += tok.original.len();
            match tok.name {
                "--print" => return Err("--print".into()),
                "--explain" => return Err("--explain".into()),
                "--sysroot" => return Err("--sysroot".into()),
                "-Z" => return Err("-Z flag (allow list is empty)".into()),
                "--crate-type" => {
                    for t in semantic::crate_types(&tok.value) {
                        if !crate_types.iter().any(|c| c == t) {
                            crate_types.push(t.to_string());
                        }
                    }
                    push_original(&mut out, &tok);
                }
                "--crate-name" => {
                    crate_name = Some(tok.value.clone());
                    push_original(&mut out, &tok);
                }
                "--target" => {
                    let v = &tok.value;
                    if semantic::custom_target(v) {
                        return Err(LocalClassification::new(
                            LocalReason::CustomTarget,
                            "custom target specification file",
                        ));
                    }
                    target = Some(v.clone());
                    push_original(&mut out, &tok);
                }
                "--out-dir" => {
                    let (arg, cp) = cx.path_arg(&tok, "", &tok.value)?;
                    out_dir = Some(cp);
                    push_flag_and(&mut out, &tok, arg);
                }
                "-o" => {
                    if tok.value == "-" {
                        return Err("output to stdout".into());
                    }
                    let (arg, cp) = cx.path_arg(&tok, "", &tok.value)?;
                    o_path = Some(cp);
                    push_flag_and(&mut out, &tok, arg);
                }
                "--extern" => {
                    // `[modifier:]name[=path]`; without a path the crate comes from the sysroot.
                    match tok.value.split_once('=') {
                        None => push_original(&mut out, &tok),
                        Some((left, path)) => {
                            let (arg, cp) = cx.path_arg(&tok, &format!("{left}="), path)?;
                            externs.push(cp);
                            push_flag_and(&mut out, &tok, arg);
                        }
                    }
                }
                "-L" => {
                    let (kind, path) = match tok.value.split_once('=') {
                        Some((k, p)) if SEARCH_KINDS.contains(&k) => (k, p),
                        _ => ("all", tok.value.as_str()),
                    };
                    let kind_prefix = if kind == "all" && !tok.value.starts_with("all=") {
                        String::new()
                    } else {
                        format!("{kind}=")
                    };
                    let (arg, cp) = cx.path_arg(&tok, &kind_prefix, path)?;
                    search_dirs.push((kind.to_string(), cp));
                    push_flag_and(&mut out, &tok, arg);
                }
                "-l" => {
                    let (kind, rest) = match tok.value.split_once('=') {
                        Some((k, n)) => (k, n),
                        None => ("dylib", tok.value.as_str()),
                    };
                    // `name:rename` links `name` under another name.
                    let name = rest.split(':').next().unwrap_or(rest);
                    if name.is_empty() {
                        return Err("-l without a name".into());
                    }
                    link_libs.push((kind.to_string(), name.to_string()));
                    push_original(&mut out, &tok);
                }
                "--emit" => {
                    if tok.value.split(',').any(str::is_empty) {
                        return Err("empty --emit kind".into());
                    }
                    let items: Vec<_> = semantic::emits(&tok.value).collect();
                    let has_path = items.iter().any(|it| it.path.is_some());
                    for it in &items {
                        let kind = it.kind;
                        if !ALLOWED_EMIT.contains(&kind) {
                            return Err(format!("--emit {kind}").into());
                        }
                        if !emits.iter().any(|e| e == kind) {
                            emits.push(kind.to_string());
                        }
                    }
                    if has_path {
                        // One flag per item, so each path is its own structured argument.
                        for it in items {
                            match it.path {
                                None => out.push(Arg::Plain(format!("--emit={}", it.kind))),
                                Some(path) => {
                                    let kind = it.kind;
                                    let cp = cx.resolve(path)?;
                                    let prefix = format!("--emit={kind}=");
                                    out.push(if looks_absolute(cx.style, path) {
                                        Arg::PrefixedPath {
                                            prefix,
                                            path: cp.clone(),
                                        }
                                    } else {
                                        Arg::Plain(format!("{prefix}{path}"))
                                    });
                                    emit_paths.push((kind.to_string(), cp));
                                }
                            }
                        }
                    } else {
                        push_original(&mut out, &tok);
                    }
                }
                "--remap-path-prefix" => {
                    // rustc splits FROM=TO at the last `=`.
                    let from = tok.value.rsplit_once('=').and_then(|(from, to)| {
                        let cp = looks_absolute(cx.style, from)
                            .then(|| ClientPath::parse(cx.style, from))
                            .flatten()?;
                        Some(Arg::RemapFrom {
                            from: cp,
                            to: to.to_string(),
                        })
                    });
                    match from {
                        Some(arg) => {
                            out.push(Arg::Plain("--remap-path-prefix".into()));
                            out.push(arg);
                        }
                        None => push_original(&mut out, &tok),
                    }
                }
                "-C" => {
                    let semantic::Codegen { key, value: val } = semantic::codegen(&tok.value);
                    match key {
                        "no-vectorize-loops" | "no-vectorize-slp" if tok.value.contains('=') => {
                            return Err(format!("-C {key} takes no value").into());
                        }
                        "incremental" => {
                            if cx.opts.strip_incremental {
                                // Dropped for the remote run; the local fallback still has it.
                            } else {
                                return Err(LocalClassification::new(
                                    LocalReason::Incremental,
                                    "-C incremental",
                                ));
                            }
                        }
                        "target-cpu" if val == "native" => {
                            return Err(LocalClassification::new(
                                LocalReason::NativeCpu,
                                "-C target-cpu=native",
                            ));
                        }
                        "profile-generate" | "profile-use" => {
                            return Err(format!("-C {key}").into());
                        }
                        "linker" if looks_absolute(cx.style, val) => {
                            let (arg, _) = cx.path_arg(&tok, "linker=", val)?;
                            push_flag_and(&mut out, &tok, arg);
                        }
                        "extra-filename" => {
                            extra = val.to_string();
                            push_original(&mut out, &tok);
                        }
                        // Kept verbatim; only a proc macro links, and `guard` decides
                        // there (same host, no paths). Checked below once the crate type is known.
                        "link-arg" | "link-args" => {
                            link_arg_values.push(val.to_string());
                            push_original(&mut out, &tok);
                        }
                        _ if !codegen_key_remote_ok(key) => {
                            return Err(format!("-C {key} is not allowed on a peer").into());
                        }
                        _ if looks_absolute(cx.style, val) => {
                            return Err(format!("-C {key} takes a path").into());
                        }
                        _ => push_original(&mut out, &tok),
                    }
                }
                // `--cfg`, `--edition`, lint levels, error format, ...: nothing to map.
                _ => push_original(&mut out, &tok),
            }
            continue;
        }

        if a.starts_with('-') {
            // Unknown flag: harmless only if no path-like value is attached or follows.
            if let Some((flag, v)) = a.split_once('=')
                && looks_absolute(cx.style, v)
            {
                return Err(format!("unknown flag {flag} with a path value").into());
            }
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('-')
                && looks_absolute(cx.style, next)
            {
                return Err(format!("unknown flag {a} followed by a path").into());
            }
            out.push(Arg::Plain(a.clone()));
            i += 1;
            continue;
        }

        // Positional: the crate root.
        if input.is_some() {
            return Err("more than one input".into());
        }
        let cp = cx.resolve(a)?;
        out.push(if looks_absolute(cx.style, a) {
            Arg::Path(cp.clone())
        } else {
            Arg::Plain(a.clone())
        });
        input = Some(cp);
        i += 1;
    }

    let input = input.ok_or("no input file")?;
    let crate_name = crate_name
        .filter(|n| !n.is_empty())
        .ok_or("no --crate-name")?;
    let out_dir = out_dir.ok_or("no --out-dir")?;
    // Cargo omits --crate-type for test harnesses; plain rustc defaults to bin.
    if crate_types.is_empty() {
        crate_types.push("bin".into());
    }
    if emits.is_empty() {
        emits.push("link".into());
    }
    let metadata_only = emits
        .iter()
        .all(|kind| matches!(kind.as_str(), "metadata" | "dep-info"));
    let links_executable =
        !metadata_only && (is_test || crate_types.iter().any(|kind| kind == "bin"));
    let controlled_link = links_executable
        && opts.host_triple == crate::msvc_linking::TARGET
        && target.as_deref().unwrap_or(opts.host_triple) == crate::msvc_linking::TARGET;
    // The target is added below; validate the same complete args the peer sees.
    let mut profile_args = out.clone();
    if target.is_none() {
        profile_args.extend([
            Arg::Plain("--target".into()),
            Arg::Plain(opts.host_triple.into()),
        ]);
    }
    let controlled_link = controlled_link && crate::msvc_linking::eligible_args(&profile_args);
    (if controlled_link {
        Ok(())
    } else {
        super::output_types_ok(&crate_types, is_test, metadata_only)
    })
    .map_err(|why| {
        let reason = if is_test {
            LocalReason::TestHarness
        } else if crate_types
            .iter()
            .any(|kind| LINK_CRATE_TYPES.contains(&kind.as_str()))
        {
            LocalReason::Linking
        } else {
            LocalReason::UnsupportedInvocation
        };
        LocalClassification::new(reason, why)
    })?;
    let is_proc_macro = crate_types.iter().any(|kind| kind == "proc-macro");
    // The executor refuses these anyway; saying so here saves the round trip.
    if is_proc_macro && link_arg_values.iter().any(|v| v.contains(['/', '\\'])) {
        return Err("-C link-arg with a path for a proc macro".into());
    }
    let (target, added_target) = match target {
        Some(t) => (t, false),
        None => {
            out.push(Arg::Plain("--target".into()));
            out.push(Arg::Plain(opts.host_triple.to_string()));
            (opts.host_triple.to_string(), true)
        }
    };

    let produced_outputs = produces(
        &cx,
        &out_dir,
        &crate_name,
        &extra,
        is_proc_macro,
        links_executable,
        &emits,
        &emit_paths,
        o_path.clone(),
    )?;
    let dep_info = if emits.iter().any(|kind| kind == "dep-info") {
        Some(
            emit_paths
                .iter()
                .rev()
                .find(|(kind, _)| kind == "dep-info")
                .map(|(_, path)| path.clone())
                .or_else(|| cx.join(&out_dir, &format!("{crate_name}{extra}.d")))
                .ok_or("cannot build dep-info file name")?,
        )
    } else {
        None
    };
    let produces = if is_test || crate_types.iter().any(|kind| kind == "bin") {
        Vec::new()
    } else {
        produced_outputs.clone()
    };
    let mut required = produced_outputs;
    required.extend(dep_info.iter().cloned());
    let artifact_plan = ArtifactPlan {
        dep_info,
        required,
        complete: emits
            .iter()
            .all(|kind| matches!(kind.as_str(), "metadata" | "link" | "dep-info"))
            && !(o_path.is_some() && emits.len() != 1),
    };

    if links_executable {
        crate::artifacts::ExactOutputContract::new(&artifact_plan).map_err(|_| {
            LocalClassification::new(LocalReason::Linking, "invalid executable output plan")
        })?;
    }

    Ok(RemoteCandidate {
        args: out,
        crate_name,
        crate_types,
        target,
        added_target,
        input,
        out_dir,
        externs,
        search_dirs,
        link_libs,
        emits,
        artifacts: artifact_plan,
        is_proc_macro,
        is_test,
        links_executable,
        produces,
    })
}

#[allow(clippy::too_many_arguments)]
fn produces(
    cx: &Ctx,
    out_dir: &ClientPath,
    name: &str,
    extra: &str,
    is_proc_macro: bool,
    links_executable: bool,
    emits: &[String],
    emit_paths: &[(String, ClientPath)],
    o_path: Option<ClientPath>,
) -> Result<Vec<ClientPath>, String> {
    let host = cx.opts.host_triple;
    let proc_macro_file = if host.contains("-windows-") {
        format!("{name}{extra}.dll")
    } else if host.contains("-apple-") {
        format!("lib{name}{extra}.dylib")
    } else {
        format!("lib{name}{extra}.so")
    };
    let mut out: Vec<ClientPath> = Vec::new();
    for kind in emits.iter().filter(|e| *e == "link" || *e == "metadata") {
        let path = match emit_paths.iter().rev().find(|(k, _)| k == kind) {
            Some((_, p)) => p.clone(),
            None => {
                let file = match (kind.as_str(), is_proc_macro, links_executable) {
                    ("metadata", _, _) => format!("lib{name}{extra}.rmeta"),
                    (_, true, _) => proc_macro_file.clone(),
                    (_, _, true) => format!("{name}{extra}.exe"),
                    _ => format!("lib{name}{extra}.rlib"),
                };
                cx.join(out_dir, &file)
                    .ok_or("cannot build output file name")?
            }
        };
        if !out.contains(&path) {
            out.push(path);
        }
    }
    if let Some(o) = o_path {
        // `-o` names the single output file.
        if out.len() != 1 {
            return Err("-o with more than one output".into());
        }
        out = vec![o];
    }
    Ok(out)
}
