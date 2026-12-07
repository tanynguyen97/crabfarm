//! Preserve client source names when the sandbox uses a different path style.

use super::sandbox::sandbox_path;
use crate::paths::{SandboxMap, host_style};
use crate::proto::{JobSpec, PathStyle};
use anyhow::Context;

pub(super) struct Portable {
    client: PathStyle,
    primary: Option<(String, String)>,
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
            "explicit rustc remaps require matching path styles"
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
            // Bound argv before spawning, including on Windows (32 K units).
            anyhow::ensure!(
                remaps.len() - start <= 512,
                "too many cross-style source paths"
            );
        }
        if let Some((original, translated)) = &primary {
            remaps.push((translated.clone(), original.clone()));
        }
        anyhow::ensure!(
            remaps[start..].iter().all(|(_, to)| !to.contains('='))
                && remaps[start..]
                    .iter()
                    .map(|(from, to)| from.len() + to.len() + 25)
                    .sum::<usize>()
                    <= 16 * 1024,
            "cross-style source remaps exceed the supported argument budget"
        );
        Ok(Some(Self { client, primary }))
    }

    /// `include!` can make rustc preserve a literal's forward slashes even on
    /// Windows (unlike `mod`). The worker cannot recover that spelling from
    /// dep-info, and included Rust can expose it through `file!()` or a panic.
    /// Treat the whole identifier conservatively, including imports/aliases.
    pub(super) fn validate_source(&self, source: &[u8]) -> anyhow::Result<()> {
        let identifier_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        anyhow::ensure!(
            !source
                .split(|b| !identifier_byte(*b))
                .any(|word| word == b"include"),
            "Rust source inclusion requires matching path styles"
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
