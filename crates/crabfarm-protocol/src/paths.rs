//! Client paths and sandbox mapping (DESIGN section 6).
//!
//! Pure functions, no I/O. Normalization is lexical (no canonicalize), so it
//! works for paths that do not exist on the executing peer.

use crate::proto::{ClientPath, PathStyle};
use std::path::{Component, Path, PathBuf};

/// Path style of the machine this process runs on.
pub fn host_style() -> PathStyle {
    if cfg!(windows) {
        PathStyle::Windows
    } else {
        PathStyle::Posix
    }
}

/// Dynamic rustc dependencies can be host-loaded proc-macro libraries. Both
/// the submitter's dependency graph and the executor use this conservative test.
pub fn is_proc_macro_lib(p: &ClientPath) -> bool {
    let lower = p.path.to_ascii_lowercase();
    lower.ends_with(".dll") || lower.ends_with(".so") || lower.ends_with(".dylib")
}

/// Translate a validated path between physical and logical cache roots.
/// Longest prefix wins; replacement is component bounded and lexical.
pub fn cache_path(
    path: &ClientPath,
    roots: &[(ClientPath, ClientPath)],
    inverse: bool,
) -> ClientPath {
    let matched = roots
        .iter()
        .map(|(physical, logical)| {
            if inverse {
                (logical, physical)
            } else {
                (physical, logical)
            }
        })
        .filter(|(from, _)| path.starts_with(from))
        .max_by_key(|(from, _)| from.path.len());
    if let Some((from, to)) = matched {
        let separator = if path.style == PathStyle::Windows {
            '\\'
        } else {
            '/'
        };
        // Prefix comparison folds Windows Unicode case; equal components need
        // not have equal UTF-8 byte lengths (Kelvin sign versus ASCII K).
        let count = from
            .path
            .split(separator)
            .filter(|part| !part.is_empty())
            .count();
        let suffix = path
            .path
            .split(separator)
            .filter(|part| !part.is_empty())
            .skip(count)
            .collect::<Vec<_>>()
            .join(&separator.to_string());
        let translated = if suffix.is_empty() {
            to.path.clone()
        } else {
            format!("{}{separator}{suffix}", to.path.trim_end_matches(separator))
        };
        if let Some(mapped) = ClientPath::parse(to.style, &translated) {
            return mapped;
        }
    }
    path.clone()
}

/// Device names Windows resolves in every directory, with or without an
/// extension (`nul.txt` is still the NUL device).
const RESERVED_DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// The characters that complete `COM`/`LPT` to a reserved device name: the
/// digits 0 to 9 and the superscripts ¹, ² and ³ (Windows reserves `COM0`,
/// `LPT0` and `COM¹` to `LPT³` as well, CF-19).
fn is_device_digit(c: char) -> bool {
    matches!(c, '0'..='9' | '¹' | '²' | '³')
}

/// One path component as it may appear in a client path and in the sandbox.
///
/// The same string is a directory name on the submitter and, mapped, on every
/// peer, so the strictest OS rules apply to both styles. `:` and `\` would make
/// `PathBuf::push` replace the whole path on a Windows peer (`D:`, `D:foo`,
/// `D:\x`); trailing dots and spaces and device names are resolved differently
/// by Windows than their text says. A client path with such a component is not
/// remote-eligible; it never reaches the sandbox.
pub fn valid_component(c: &str) -> bool {
    if c.is_empty() || c == "." || c == ".." || c.ends_with('.') || c.ends_with(' ') {
        return false;
    }
    if c.chars().any(|ch| {
        ch.is_control() || matches!(ch, ':' | '\\' | '/' | '<' | '>' | '"' | '|' | '?' | '*')
    }) {
        return false;
    }
    let stem = c.split('.').next().unwrap_or(c).trim_end_matches(' ');
    let up = stem.to_ascii_uppercase();
    if RESERVED_DEVICES.contains(&up.as_str()) {
        return false;
    }
    let numbered = |prefix: &str| {
        up.strip_prefix(prefix)
            .is_some_and(|d| d.chars().count() == 1 && d.chars().all(is_device_digit))
    };
    !(numbered("COM") || numbered("LPT"))
}

/// Resolve `.`/`..` lexically. `floor` components can never be popped (the
/// server and share of a UNC path); popping past the floor is an error.
fn normalize_components(raw: &str, sep: char, floor: usize) -> Option<Vec<&str>> {
    let mut out: Vec<&str> = Vec::new();
    for c in raw.split(sep) {
        match c {
            "" | "." => {}
            ".." => {
                if out.len() <= floor {
                    return None;
                }
                out.pop();
            }
            c if !valid_component(c) => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

fn parse_windows(input: &str) -> Option<String> {
    let s = input.replace('/', "\\");
    let (unc, rest): (bool, &str) = if let Some(r) = strip_prefix_ci(&s, r"\\?\UNC\") {
        (true, r)
    } else if let Some(r) = s.strip_prefix(r"\\?\") {
        (false, r)
    } else if let Some(r) = s.strip_prefix(r"\\") {
        (true, r)
    } else {
        (false, s.as_str())
    };
    if unc {
        let comps = normalize_components(rest, '\\', 2)?;
        if comps.len() < 2 {
            return None;
        }
        return Some(format!(r"\\{}", comps.join("\\")));
    }
    let b = rest.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        // `C:foo` (drive-relative), `C:`, device paths and relative paths.
        return None;
    }
    let comps = normalize_components(&rest[3..], '\\', 0)?;
    let drive = (b[0] as char).to_ascii_uppercase();
    if comps.is_empty() {
        Some(format!("{drive}:\\"))
    } else {
        Some(format!("{drive}:\\{}", comps.join("\\")))
    }
}

fn parse_posix(s: &str) -> Option<String> {
    if !s.starts_with('/') {
        return None;
    }
    let comps = normalize_components(s, '/', 0)?;
    Some(format!("/{}", comps.join("/")))
}

impl ClientPath {
    /// Parse and normalize an absolute path string in the given style.
    /// Windows: uppercase drive letter, strip `\\?\` (and `\\?\UNC\`), accept
    /// `/` as separator, collapse `.`/`..` lexically, no trailing separator
    /// (except a bare root like `C:\`). Returns `None` for relative paths.
    pub fn parse(style: PathStyle, s: &str) -> Option<ClientPath> {
        let path = match style {
            PathStyle::Windows => parse_windows(s)?,
            PathStyle::Posix => parse_posix(s)?,
        };
        Some(ClientPath { style, path })
    }

    /// Absolute path on this machine (style = this OS). Relative paths are
    /// joined to `cwd` first.
    pub fn from_local(p: &Path, cwd: &Path) -> Option<ClientPath> {
        let joined = if p.is_absolute() {
            p.to_path_buf()
        } else {
            cwd.join(p)
        };
        ClientPath::parse(host_style(), joined.to_str()?)
    }

    /// This path as a local `PathBuf` (only meaningful on the submitting machine).
    pub fn to_local(&self) -> PathBuf {
        PathBuf::from(&self.path)
    }

    /// Root string and the components below it. Tolerates hand-built values
    /// (the fields are public) by returning an empty component list.
    fn split(&self) -> (String, Vec<&str>) {
        match self.style {
            PathStyle::Posix => (
                "/".to_string(),
                self.path.split('/').filter(|c| !c.is_empty()).collect(),
            ),
            PathStyle::Windows => {
                if let Some(rest) = self.path.strip_prefix(r"\\") {
                    let all: Vec<&str> = rest.split('\\').filter(|c| !c.is_empty()).collect();
                    if all.len() < 2 {
                        return (self.path.clone(), Vec::new());
                    }
                    (format!(r"\\{}\{}", all[0], all[1]), all[2..].to_vec())
                } else {
                    let drive = self.path.get(..2).unwrap_or("");
                    let rest = self.path.get(3..).unwrap_or("");
                    (
                        format!("{drive}\\"),
                        rest.split('\\').filter(|c| !c.is_empty()).collect(),
                    )
                }
            }
        }
    }

    /// True if `self` equals `prefix` or lies under it (component-wise;
    /// case-insensitive for Windows style).
    pub fn starts_with(&self, prefix: &ClientPath) -> bool {
        if self.style != prefix.style {
            return false;
        }
        let (r1, c1) = self.split();
        let (r2, c2) = prefix.split();
        if c2.len() > c1.len() {
            return false;
        }
        match self.style {
            PathStyle::Windows => {
                r1.to_lowercase() == r2.to_lowercase()
                    && c2
                        .iter()
                        .zip(&c1)
                        .all(|(a, b)| a.to_lowercase() == b.to_lowercase())
            }
            PathStyle::Posix => r1 == r2 && c2.iter().zip(&c1).all(|(a, b)| a == b),
        }
    }

    /// The root this path belongs to: `C:\` for Windows drive paths,
    /// `\\server\share` for UNC, `/` for Posix.
    pub fn root(&self) -> ClientPath {
        ClientPath {
            style: self.style,
            path: self.split().0,
        }
    }

    /// Directory names below the sandbox root, in order. `None` when the value
    /// is not a well-formed client path: fields are public, so a hand-built
    /// value from the network gets the same component checks as `parse`.
    fn sandbox_parts(&self) -> Option<Vec<String>> {
        let (root, comps) = self.split();
        let mut out: Vec<String> = match self.style {
            PathStyle::Posix => vec!["_".to_string()],
            PathStyle::Windows => match root.strip_prefix(r"\\") {
                Some(unc) => {
                    let names: Vec<&str> = unc.split('\\').collect();
                    if names.len() != 2 {
                        return None;
                    }
                    std::iter::once("UNC".to_string())
                        .chain(names.into_iter().map(str::to_string))
                        .collect()
                }
                None => {
                    let b = root.as_bytes();
                    if b.len() != 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\'
                    {
                        return None;
                    }
                    vec![(b[0] as char).to_string()]
                }
            },
        };
        out.extend(comps.into_iter().map(str::to_string));
        out.iter().all(|c| valid_component(c)).then_some(out)
    }
}

/// Maps client paths into a job sandbox root on the executing peer and back.
#[derive(Clone, Debug)]
pub struct SandboxMap {
    pub root: PathBuf,
}

impl SandboxMap {
    pub fn new(root: PathBuf) -> Self {
        SandboxMap { root }
    }

    /// `C:\a\b` -> `<root>/C/a/b`, `\\srv\share\a` -> `<root>/UNC/srv/share/a`,
    /// `/a/b` -> `<root>/_/a/b`.
    ///
    /// `None` for a path with an unsafe component (CF-7). Every component is a
    /// single plain name (no `:`, `\`, `/`, `..`), so `push` can neither replace
    /// the path (`D:`, `D:\x`) nor climb out of it; the result is checked to lie
    /// strictly below the root anyway.
    pub fn to_sandbox(&self, p: &ClientPath) -> Option<PathBuf> {
        let mut out = self.root.clone();
        for part in p.sandbox_parts()? {
            out.push(part);
        }
        let rel = out.strip_prefix(&self.root).ok()?;
        rel.components()
            .all(|c| matches!(c, Component::Normal(_)))
            .then_some(out)
    }

    /// Inverse of `to_sandbox`; `None` if `p` is not under `root`.
    pub fn from_sandbox(&self, p: &Path, style: PathStyle) -> Option<ClientPath> {
        let rel = p.strip_prefix(&self.root).ok()?;
        let mut parts: Vec<&str> = Vec::new();
        for c in rel.components() {
            match c {
                Component::Normal(s) => parts.push(s.to_str()?),
                Component::CurDir => {}
                _ => return None,
            }
        }
        let (first, rest) = parts.split_first()?;
        let candidate = match style {
            PathStyle::Posix => {
                if *first != "_" {
                    return None;
                }
                format!("/{}", rest.join("/"))
            }
            PathStyle::Windows if *first == "UNC" => {
                if rest.len() < 2 {
                    return None;
                }
                format!(r"\\{}", rest.join("\\"))
            }
            PathStyle::Windows => {
                if first.len() != 1 || !first.as_bytes()[0].is_ascii_alphabetic() {
                    return None;
                }
                format!("{first}:\\{}", rest.join("\\"))
            }
        };
        ClientPath::parse(style, &candidate)
    }

    /// The sandbox path as rustc on this host prints it: host separators
    /// (on Windows `R\C\a\b`, never mixed). Use this for every sandbox path
    /// rendered into an argument or environment value, so output rewriting
    /// can find it again.
    ///
    /// Callers validate every path with `to_sandbox` first; for a path that
    /// fails it still returns a string inside the root, never one outside.
    pub fn render(&self, p: &ClientPath) -> String {
        let path = self
            .to_sandbox(p)
            .unwrap_or_else(|| self.root.join("_invalid_path_"));
        let s = path.to_string_lossy().into_owned();
        if cfg!(windows) {
            s.replace('/', "\\")
        } else {
            s
        }
    }

    /// `(sandbox root string, client root string)` for every distinct root of
    /// `paths`, for `--remap-path-prefix` and output rewriting. The sandbox
    /// side is rendered as rustc on this host will print it; the client side is
    /// the root as `ClientPath::root` gives it (`C:\`, `\\srv\share`, `/`).
    /// Longest sandbox string first.
    pub fn remaps<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a ClientPath>,
    ) -> Vec<(String, String)> {
        let mut roots: Vec<ClientPath> = Vec::new();
        for p in paths {
            let r = p.root();
            if !roots.contains(&r) {
                roots.push(r);
            }
        }
        let mut out: Vec<(String, String)> = roots
            .iter()
            .map(|r| (self.render(r), r.path.clone()))
            .collect();
        out.sort_by_key(|(s, _)| std::cmp::Reverse(s.len()));
        out
    }
}

#[cfg(test)]
mod tests;
