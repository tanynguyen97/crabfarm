//! Parse and classify a rustc command line (DESIGN section 5).
//!
//! Principle: when in doubt, `Local`. A flag this module does not know is
//! passed through verbatim, unless it carries something that looks like an
//! absolute path, because such a path would not exist on a peer.

use crate::proto::{Arg, ClientPath, PathStyle};
use std::path::Path;

/// Result of classifying one invocation.
// The candidate is the common large case and is consumed once; boxing it would
// only change the interface the other packages build on.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Classified {
    /// Run locally without contacting the node. `why` is for debug logs.
    Local { why: String },
    /// Candidate for remote execution.
    Remote(RemoteCandidate),
}

#[derive(Debug, Clone)]
pub struct RemoteCandidate {
    /// Structured args after argfile expansion, with `--target` added when
    /// absent (`added_target`) and `-C incremental` removed when
    /// `strip_incremental`. Every absolute path is an `Arg::Path`-like variant.
    /// Relative paths stay `Plain` (rustc runs in the mapped client cwd, so
    /// diagnostics keep showing the same relative paths as a local run).
    /// A `-C linker=<absolute path>` is kept as `PrefixedPath` with prefix
    /// `-Clinker=` (or `linker=` after a separate `-C`): the executor decides
    /// whether the file exists on its host and drops the flag if not.
    pub args: Vec<Arg>,
    pub crate_name: String,
    pub crate_types: Vec<String>,
    pub target: String,
    pub added_target: bool,
    /// Primary input `.rs` file.
    pub input: ClientPath,
    pub out_dir: ClientPath,
    /// `--extern` files.
    pub externs: Vec<ClientPath>,
    /// `-L` search dirs with their kind (`dependency`, `native`, `all`, `crate`,
    /// `framework`; `all` when no kind given).
    pub search_dirs: Vec<(String, ClientPath)>,
    /// `-l` libraries: (kind, name), kind `dylib` when none given;
    /// modifiers like `static:+bundle` are kept in kind.
    pub link_libs: Vec<(String, String)>,
    pub emits: Vec<String>,
    pub is_proc_macro: bool,
    /// Library files this invocation will produce in out_dir
    /// (`lib<name><extra-filename>.rlib/.rmeta`, proc-macro library named per
    /// host OS: `<name><extra>.dll`, `lib<name><extra>.so`, `lib<name><extra>.dylib`),
    /// from `--crate-name`, `-C extra-filename`, crate types and emits.
    pub produces: Vec<ClientPath>,
}

pub struct ClassifyOptions<'a> {
    /// Host triple of the local rustc (`rustc -vV` host).
    pub host_triple: &'a str,
    pub cwd: &'a Path,
    pub style: PathStyle,
    /// `remote_incremental = "strip"`.
    pub strip_incremental: bool,
}

/// Expand `@file` arguments (one arg per line, UTF-8, CRLF tolerated).
/// Reads the files; errors are returned so the caller runs locally.
/// Like rustc, expansion is not recursive.
pub fn expand_argfiles(args: &[String]) -> std::io::Result<Vec<String>> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        match a.strip_prefix('@') {
            Some(file) if !file.is_empty() => {
                let text = std::fs::read_to_string(file)?;
                // `lines()` drops `\r\n` and `\n` alike and the final terminator.
                out.extend(text.lines().map(str::to_string));
            }
            _ => out.push(a.clone()),
        }
    }
    Ok(out)
}

/// Classify expanded args (without the rustc path).
pub fn classify(args: &[String], opts: &ClassifyOptions) -> Classified {
    match classify_inner(args, opts) {
        Ok(c) => Classified::Remote(c),
        Err(why) => Classified::Local { why },
    }
}

pub(crate) const ALLOWED_EMIT: [&str; 3] = ["dep-info", "metadata", "link"];

/// `-C` keys a job may carry to a peer (CF-19): the ones cargo passes for its
/// profiles (`opt-level`, `debuginfo`, `debug-assertions`, `overflow-checks`,
/// `codegen-units`, `panic`, `strip`, `lto`, `embed-bitcode`, `split-debuginfo`,
/// `metadata`, `extra-filename`, `prefer-dynamic` for proc macros) and the
/// code-generation switches users put into `RUSTFLAGS` or target config. Every
/// other key (`instrument-coverage`, `profile-generate`, `save-temps`, `ar`,
/// `dlltool`, `llvm-args`, `remark`, `passes`, ...) keeps the job local. The
/// path-like ones (`linker`, `link-arg(s)`, `incremental`, `target-cpu=native`)
/// have their own rules in the classifier and in `guard`.
pub(crate) const CODEGEN_REMOTE_OK: [&str; 23] = [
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
];

/// True when `-C key=...` may run on a peer (see [`CODEGEN_REMOTE_OK`]).
pub(crate) fn codegen_key_remote_ok(key: &str) -> bool {
    CODEGEN_REMOTE_OK.contains(&key)
}
const LINK_CRATE_TYPES: [&str; 4] = ["bin", "dylib", "cdylib", "staticlib"];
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
    lead: String,
    /// The flag argument itself for the separate form.
    flag_text: Option<String>,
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

fn classify_inner(args: &[String], opts: &ClassifyOptions) -> Result<RemoteCandidate, String> {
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
            "--test" => return Err("test harness build".into()),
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
                    for t in tok
                        .value
                        .split(',')
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                    {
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
                    if v.ends_with(".json") || v.contains('/') || v.contains('\\') {
                        return Err("custom target specification file".into());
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
                    let items: Vec<&str> = tok.value.split(',').filter(|s| !s.is_empty()).collect();
                    let has_path = items.iter().any(|it| it.contains('='));
                    for it in &items {
                        let kind = it.split_once('=').map_or(*it, |(k, _)| k);
                        if !ALLOWED_EMIT.contains(&kind) {
                            return Err(format!("--emit {kind}"));
                        }
                        if !emits.iter().any(|e| e == kind) {
                            emits.push(kind.to_string());
                        }
                    }
                    if has_path {
                        // One flag per item, so each path is its own structured argument.
                        for it in items {
                            match it.split_once('=') {
                                None => out.push(Arg::Plain(format!("--emit={it}"))),
                                Some((kind, path)) => {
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
                    let (key, val) = tok
                        .value
                        .split_once('=')
                        .unwrap_or((tok.value.as_str(), ""));
                    match key {
                        "incremental" => {
                            if cx.opts.strip_incremental {
                                // Dropped for the remote run; the local fallback still has it.
                            } else {
                                return Err("-C incremental".into());
                            }
                        }
                        "target-cpu" if val == "native" => {
                            return Err("-C target-cpu=native".into());
                        }
                        "profile-generate" | "profile-use" => return Err(format!("-C {key}")),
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
                            return Err(format!("-C {key} is not allowed on a peer"));
                        }
                        _ if looks_absolute(cx.style, val) => {
                            return Err(format!("-C {key} takes a path"));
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
                return Err(format!("unknown flag {flag} with a path value"));
            }
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('-')
                && looks_absolute(cx.style, next)
            {
                return Err(format!("unknown flag {a} followed by a path"));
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
    // rustc's default is a binary; cargo always passes --crate-type for library builds.
    if crate_types.is_empty() {
        return Err("no --crate-type".into());
    }
    if let Some(t) = crate_types
        .iter()
        .find(|t| LINK_CRATE_TYPES.contains(&t.as_str()))
    {
        return Err(format!("crate type {t} links"));
    }
    if let Some(t) = crate_types
        .iter()
        .find(|t| !matches!(t.as_str(), "lib" | "rlib" | "proc-macro"))
    {
        return Err(format!("unknown crate type {t}"));
    }
    let is_proc_macro = crate_types.iter().any(|t| t == "proc-macro");
    if is_proc_macro && crate_types.len() > 1 {
        return Err("proc-macro mixed with other crate types".into());
    }
    // The executor refuses these anyway; saying so here saves the round trip.
    if is_proc_macro && link_arg_values.iter().any(|v| v.contains(['/', '\\'])) {
        return Err("-C link-arg with a path for a proc macro".into());
    }
    if emits.is_empty() {
        emits.push("link".into());
    }

    let (target, added_target) = match target {
        Some(t) => (t, false),
        None => {
            out.push(Arg::Plain("--target".into()));
            out.push(Arg::Plain(opts.host_triple.to_string()));
            (opts.host_triple.to_string(), true)
        }
    };

    let produces = produces(
        &cx,
        &out_dir,
        &crate_name,
        &extra,
        is_proc_macro,
        &emits,
        &emit_paths,
        o_path,
    )?;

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
        is_proc_macro,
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
        let path = match emit_paths.iter().find(|(k, _)| k == kind) {
            Some((_, p)) => p.clone(),
            None => {
                let file = match (kind.as_str(), is_proc_macro) {
                    ("metadata", _) => format!("lib{name}{extra}.rmeta"),
                    (_, true) => proc_macro_file.clone(),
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

/// Render structured args to strings, using `map` for each client path
/// (identity rendering for a local run, sandbox mapping on a peer).
///
/// `classify` always emits `--remap-path-prefix` as its own `Plain` argument
/// followed by one `RemapFrom` holding the value, which renders to
/// `<mapped FROM>=<TO>`.
pub fn render_args(args: &[Arg], map: &dyn Fn(&ClientPath) -> String) -> Vec<String> {
    args.iter()
        .map(|a| match a {
            Arg::Plain(s) => s.clone(),
            Arg::Path(p) => map(p),
            Arg::PrefixedPath { prefix, path } => format!("{prefix}{}", map(path)),
            Arg::RemapFrom { from, to } => format!("{}={to}", map(from)),
        })
        .collect()
}

/// True when an invocation is a build-script probe (CF-42): `OUT_DIR` is set
/// and either `--out-dir` or the primary input file lies under `OUT_DIR`.
/// Build scripts (`anyhow`, `thiserror`, `proc_macro2`, `autocfg`, ...) invoke
/// `rustc` through `RUSTC_WRAPPER` on small compiler-feature probes whose
/// failure on stable is expected; keeping them local avoids wasted round trips
/// and false remote-failure counts.
pub fn is_build_script_probe(cand: &RemoteCandidate, out_dir_env: Option<&str>) -> bool {
    let Some(env_out) = out_dir_env.filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(env_cp) = ClientPath::parse(cand.out_dir.style, env_out) else {
        return false;
    };
    cand.out_dir.starts_with(&env_cp) || cand.input.starts_with(&env_cp)
}

#[cfg(test)]
mod tests;
