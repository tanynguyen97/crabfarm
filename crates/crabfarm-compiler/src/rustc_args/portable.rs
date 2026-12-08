//! Convert only known path positions in validated rustc arguments.

use super::parser::{SEARCH_KINDS, looks_absolute, parse_flag};
use crate::proto::PathStyle;

/// Prepare rendered (already validated) arguments for a different path style.
/// Structured paths have already been rendered for the worker. Returns the
/// original and worker spellings of the relative primary source, if any.
pub fn translate_relative_paths(
    args: &mut [String],
    client: PathStyle,
    worker: PathStyle,
) -> Result<Option<(String, String)>, String> {
    if client == worker {
        return Ok(None);
    }
    let convert = |path: &str| {
        if client == PathStyle::Windows
            && !looks_absolute(PathStyle::Windows, path)
            && !looks_absolute(PathStyle::Posix, path)
        {
            path.replace('\\', "/")
        } else {
            path.to_string()
        }
    };
    let mut source = None;
    let mut index = 0;
    while index < args.len() {
        if let Some(flag) = parse_flag(args, index)? {
            let convert_suffix = |item: &str| match item.split_once('=') {
                Some((key, path)) => format!("{key}={}", convert(path)),
                None => item.to_string(),
            };
            let value = match flag.name {
                "--out-dir" | "-o" => Some(convert(&flag.value)),
                "--extern" => Some(convert_suffix(&flag.value)),
                "-L" => Some(match flag.value.split_once('=') {
                    Some((kind, _)) if SEARCH_KINDS.contains(&kind) => convert_suffix(&flag.value),
                    _ => convert(&flag.value),
                }),
                "--emit" => Some(
                    flag.value
                        .split(',')
                        .map(convert_suffix)
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                _ => None,
            };
            let count = flag.original.len();
            if let Some(value) = value {
                args[index + count - 1] = format!("{}{value}", flag.lead);
            }
            index += count;
            continue;
        }
        let arg = &mut args[index];
        if !arg.starts_with('-')
            && !looks_absolute(PathStyle::Windows, arg)
            && !looks_absolute(PathStyle::Posix, arg)
        {
            let worker = convert(arg);
            source = Some((arg.clone(), worker.clone()));
            *arg = worker;
        }
        index += 1;
    }
    Ok(source)
}
