//! Preserve client source names when the sandbox uses a different path style.

use super::sandbox::sandbox_path;
use crate::paths::{SandboxMap, host_style};
use crate::proto::{JobSpec, PathStyle};
use anyhow::Context;

/// Static reasons are safe to relay and log; underlying errors may contain
/// source text, environment values, or private filesystem paths.
#[derive(Debug, Clone, Copy, thiserror::Error)]
pub(crate) enum CrossStyleRefusal {
    #[error("cross-style job requires explicit source remaps")]
    ExplicitRemaps,
    #[error("cross-style source remaps exceed the supported budget")]
    SourceMapBudget,
    #[error("Rust source inclusion requires matching path styles")]
    SourceInclusion,
    #[error("cannot tokenize cross-style Rust source or cfg")]
    Tokens,
    #[error("compiler response-file arguments cannot contain line breaks")]
    Arguments,
}

impl CrossStyleRefusal {
    pub(crate) fn from_message(message: &str) -> Option<Self> {
        [
            Self::ExplicitRemaps,
            Self::SourceMapBudget,
            Self::SourceInclusion,
            Self::Tokens,
            Self::Arguments,
        ]
        .into_iter()
        .find(|reason| reason.to_string() == message)
    }
}

pub(super) struct Portable {
    client: PathStyle,
    primary: Option<(String, String)>,
    cfg: std::collections::HashSet<String>,
}

impl Portable {
    pub(super) fn prepare(
        spec: &JobSpec,
        map: &SandboxMap,
        args: &mut [String],
        remaps: &mut Vec<(String, String)>,
    ) -> anyhow::Result<Option<Self>> {
        let client = spec.cwd.style;
        let worker = host_style();
        if client == worker {
            return Ok(None);
        }
        let primary = crabfarm_compiler::rustc_args::translate_relative_paths(args, client, worker)
            .map_err(anyhow::Error::msg)?;
        anyhow::ensure!(
            !args.iter().any(|arg| arg.starts_with("--remap-path-")),
            CrossStyleRefusal::ExplicitRemaps
        );
        let cwd = sandbox_path(map, &spec.cwd)?;
        let start = remaps.len();
        remaps.push((map.render(&spec.cwd), spec.cwd.path.clone()));
        let dot = primary
            .as_ref()
            .and_then(|(original, _)| original.get(..2).filter(|s| matches!(*s, "./" | ".\\")));
        // Rustc joins a remap's suffix with the worker's separator. Exact
        // mappings keep the submitter's separators in source locations.
        for input in spec.inputs.iter().filter(|i| is_rust_source(&i.path.path)) {
            let physical = sandbox_path(map, &input.path)?;
            if primary.is_some()
                && let Ok(rel) = physical.strip_prefix(&cwd)
            {
                let rel = rel.to_str().context("non-UTF-8 sandbox source")?;
                // The crate root's leading `./` or `.\` also appears in
                // child module names when Cargo passes it explicitly.
                remaps.push((
                    rel.to_owned(),
                    format!("{}{}", dot.unwrap_or(""), spell(rel, client)),
                ));
            } else {
                remaps.push((map.render(&input.path), input.path.path.clone()));
            }
            // Bound source-map work; transport uses a rustc response file.
            anyhow::ensure!(
                remaps.len() - start <= 4097,
                CrossStyleRefusal::SourceMapBudget
            );
        }
        if let Some((original, translated)) = &primary {
            remaps.push((translated.clone(), original.clone()));
        }
        anyhow::ensure!(
            remaps[start..]
                .iter()
                .all(|(_, to)| !to.contains(['=', '\r', '\n']))
                && remaps[start..]
                    .iter()
                    .map(|(from, to)| from.len() + to.len() + 25)
                    .sum::<usize>()
                    <= 1024 * 1024,
            CrossStyleRefusal::SourceMapBudget
        );
        let mut cfg = std::collections::HashSet::new();
        for (index, arg) in args.iter().enumerate() {
            let value = arg.strip_prefix("--cfg=").or_else(|| {
                (arg == "--cfg")
                    .then(|| args.get(index + 1).map(String::as_str))
                    .flatten()
            });
            if let Some(value) = value {
                let tokens = value
                    .parse::<proc_macro2::TokenStream>()
                    .map_err(|_| anyhow::Error::from(CrossStyleRefusal::Tokens))?;
                // Cargo uses ordinary quoted feature names. Refuse alternate
                // encodings rather than misreading an enabled feature as absent.
                if matches!(tokens.clone().into_iter().next(), Some(proc_macro2::TokenTree::Ident(key)) if key == "feature" || key == "r#feature")
                {
                    anyhow::ensure!(plain_feature(&tokens).is_some(), CrossStyleRefusal::Tokens);
                }
                cfg.insert(tokens.to_string());
            }
        }
        Ok(Some(Self {
            client,
            primary,
            cfg,
        }))
    }

    /// Inclusion may preserve literal separators unlike `mod`. Inspect tokens,
    /// including macro bodies and aliases, but ignore comments and literals.
    pub(super) fn validate_source(&self, source: &[u8]) -> anyhow::Result<()> {
        let text = std::str::from_utf8(source).map_err(|_| CrossStyleRefusal::Tokens)?;
        let tokens = text
            .parse::<proc_macro2::TokenStream>()
            .map_err(|_| anyhow::Error::from(CrossStyleRefusal::Tokens))?;
        anyhow::ensure!(
            !has_source_inclusion(tokens, &self.cfg, true),
            CrossStyleRefusal::SourceInclusion
        );
        Ok(())
    }

    pub(super) fn dep_info(&self, contents: &str) -> String {
        // rustc emits the actual paths it opened, even with --remap-path-scope=all.
        // Keep Makefile escaping and env-dep comments; Windows drive colons are
        // part of the path, not rule separators.
        let mut rewritten = String::with_capacity(contents.len());
        let primary = self
            .primary
            .as_ref()
            .map(|(original, path)| (original.replace(' ', "\\ "), spell(path, self.client)));
        for line in contents.split_inclusive('\n') {
            if line.starts_with('#') {
                rewritten.push_str(line);
                continue;
            }
            let mut start = 0;
            let mut escaped = false;
            let bytes = line.as_bytes();
            for (i, c) in line.char_indices() {
                let boundary = match c {
                    ' ' => !escaped,
                    '\r' | '\n' => true,
                    ':' => bytes.get(i + 1).is_none_or(u8::is_ascii_whitespace),
                    _ => false,
                };
                if boundary {
                    let token = &line[start..i];
                    write_token(&mut rewritten, token, self.client, primary.as_ref());
                    rewritten.push(c);
                    start = i + c.len_utf8();
                }
                escaped = c == '\\';
            }
            write_token(
                &mut rewritten,
                &line[start..],
                self.client,
                primary.as_ref(),
            );
        }
        rewritten
    }
}

pub(super) fn is_rust_source(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("rs"))
}

// A basename has identical spelling under `mod` and `include!`. Directory
// literals and computed paths need more information and remain local.
fn basename_include(group: &proc_macro2::Group) -> bool {
    use proc_macro2::TokenTree;
    let mut tokens = group.stream().into_iter();
    let Some(TokenTree::Literal(literal)) = tokens.next() else {
        return false;
    };
    if tokens.next().is_some() {
        return false;
    }
    let literal = literal.to_string();
    let Some(name) = literal.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return false;
    };
    name.ends_with(".rs")
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn plain_feature(tokens: &proc_macro2::TokenStream) -> Option<String> {
    use proc_macro2::TokenTree;
    let parts: Vec<_> = tokens.clone().into_iter().collect();
    let [
        TokenTree::Ident(key),
        TokenTree::Punct(eq),
        TokenTree::Literal(value),
    ] = parts.as_slice()
    else {
        return None;
    };
    if key != "feature" || eq.as_char() != '=' {
        return None;
    }
    let literal = value.to_string();
    let name = literal.strip_prefix('"')?.strip_suffix('"')?;
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    Some(tokens.to_string())
}

// Evaluate only Cargo features. Unknown cfg predicates stay conservative.
fn feature_cfg(
    tokens: proc_macro2::TokenStream,
    cfg: &std::collections::HashSet<String>,
) -> Option<bool> {
    use proc_macro2::TokenTree;
    let tokens: Vec<_> = tokens.into_iter().collect();
    match tokens.as_slice() {
        [
            TokenTree::Ident(key),
            TokenTree::Punct(eq),
            TokenTree::Literal(_),
        ] if key == "feature" && eq.as_char() == '=' => {
            let stream = tokens.into_iter().collect();
            Some(cfg.contains(&plain_feature(&stream)?))
        }
        [TokenTree::Ident(op), TokenTree::Group(group)] => {
            let mut parts = Vec::new();
            let mut part = proc_macro2::TokenStream::new();
            for token in group.stream() {
                if matches!(&token, TokenTree::Punct(p) if p.as_char() == ',') {
                    parts.push(feature_cfg(part, cfg));
                    part = proc_macro2::TokenStream::new();
                } else {
                    part.extend([token]);
                }
            }
            if !part.is_empty() {
                parts.push(feature_cfg(part, cfg));
            }
            match op.to_string().as_str() {
                "not" if parts.len() == 1 => parts[0].map(|v| !v),
                "all" if parts.contains(&Some(false)) => Some(false),
                "all" if parts.iter().all(|v| *v == Some(true)) => Some(true),
                "any" if parts.contains(&Some(true)) => Some(true),
                "any" if parts.iter().all(|v| *v == Some(false)) => Some(false),
                _ => None,
            }
        }
        _ => None,
    }
}

fn has_source_inclusion(
    tokens: proc_macro2::TokenStream,
    cfg: &std::collections::HashSet<String>,
    top_level: bool,
) -> bool {
    use proc_macro2::{Delimiter, TokenTree};
    let tokens: Vec<_> = tokens.into_iter().collect();
    let mut index = 0;
    let mut disabled = false;
    while index < tokens.len() {
        // Only suppress a directly attributed include! invocation, never a
        // macro definition that could later be expanded with different cfg.
        if let Some([TokenTree::Punct(hash), TokenTree::Group(attr)]) = tokens.get(index..index + 2)
            && hash.as_char() == '#'
            && attr.delimiter() == Delimiter::Bracket
        {
            let attr: Vec<_> = attr.stream().into_iter().collect();
            if top_level
                && let [TokenTree::Ident(name), TokenTree::Group(predicate)] = attr.as_slice()
                && name == "cfg"
                && feature_cfg(predicate.stream(), cfg) == Some(false)
            {
                disabled = true;
            }
            if has_source_inclusion(
                std::iter::once(tokens[index + 1].clone()).collect(),
                cfg,
                false,
            ) {
                return true;
            }
            index += 2;
            continue;
        }
        let previous_was_dot =
            index > 0 && matches!(&tokens[index - 1], TokenTree::Punct(p) if p.as_char() == '.');
        match &tokens[index] {
            TokenTree::Ident(ident)
                if !previous_was_dot
                    && matches!(ident.to_string().as_str(), "include" | "r#include") =>
            {
                if let Some([TokenTree::Punct(bang), TokenTree::Group(group)]) =
                    tokens.get(index + 1..index + 3)
                    && bang.as_char() == '!'
                    && group.delimiter() == Delimiter::Parenthesis
                    && (disabled || basename_include(group))
                {
                    index += 3;
                    disabled = false;
                    continue;
                }
                return true;
            }
            TokenTree::Group(group) if has_source_inclusion(group.stream(), cfg, false) => {
                return true;
            }
            _ => {}
        }
        disabled = false;
        index += 1;
    }
    false
}

fn write_token(
    out: &mut String,
    token: &str,
    client: PathStyle,
    primary: Option<&(String, String)>,
) {
    if token.is_empty() || is_absolute(token, client) {
        out.push_str(token);
        return;
    }
    // Keep `\ ` distinct from a directory separator.
    let path = spell(&token.replace("\\ ", " "), client);
    if let Some((original, _)) = primary.filter(|(_, translated)| *translated == path) {
        out.push_str(original);
    } else {
        out.push_str(&path.replace(' ', "\\ "));
    }
}

fn is_absolute(path: &str, client: PathStyle) -> bool {
    match client {
        PathStyle::Windows => {
            path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':')
        }
        PathStyle::Posix => path.starts_with('/'),
    }
}

fn spell(path: &str, client: PathStyle) -> String {
    match client {
        PathStyle::Windows => path.replace('/', "\\"),
        PathStyle::Posix => path.replace('\\', "/"),
    }
}

#[cfg(test)]
mod tests;
