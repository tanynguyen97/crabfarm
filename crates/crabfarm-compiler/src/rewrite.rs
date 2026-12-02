//! Rewrite rustc output from sandbox paths to client paths
//! (DESIGN section 6).

use serde_json::Value;

/// Ordered `(sandbox prefix, client prefix)` pairs, longest sandbox prefix
/// first. Built from `SandboxMap::remaps`.
#[derive(Clone, Debug, Default)]
pub struct Rewriter {
    pub pairs: Vec<(String, String)>,
    /// Client is Windows: convert `/` to `\` inside a rewritten path token.
    pub client_windows: bool,
}

fn is_sep(b: u8) -> bool {
    b == b'/' || b == b'\\'
}

/// Does `s[at..]` start with `prefix`, treating `/` and `\` as equal? rustc
/// joins path parts with the host separator, but a path that came from a
/// `--remap-path-prefix` or a macro may mix them.
fn matches_at(s: &str, at: usize, prefix: &str) -> Option<usize> {
    let end = at.checked_add(prefix.len())?;
    let hay = s.as_bytes().get(at..end)?;
    let ok = hay
        .iter()
        .zip(prefix.as_bytes())
        .all(|(a, b)| a == b || (is_sep(*a) && is_sep(*b)));
    ok.then_some(end)
}

/// Dep-info files escape a space in a path as `\ `.
fn dep_escape(s: &str) -> String {
    s.replace(' ', "\\ ")
}

impl Rewriter {
    /// Build from `SandboxMap::remaps` output (any order).
    pub fn new(pairs: Vec<(String, String)>, client_windows: bool) -> Self {
        let mut pairs = pairs;
        pairs.sort_by_key(|(s, _)| std::cmp::Reverse(s.len()));
        Rewriter {
            pairs,
            client_windows,
        }
    }

    /// Rewrite one stderr line. JSON lines (start with `{`) are parsed with
    /// serde_json and every string value is rewritten (including the
    /// `rendered` field), then re-serialized compactly; other lines are
    /// rewritten as text. Unparseable JSON falls back to text rewriting.
    /// A line that contains no sandbox path is returned byte for byte.
    pub fn stderr_line(&self, line: &str) -> String {
        if line.trim_start().starts_with('{')
            && let Ok(mut v) = serde_json::from_str::<Value>(line)
        {
            if self.value(&mut v) {
                // Re-serializing cannot fail for a Value; keep the original on the impossible path.
                return serde_json::to_string(&v).unwrap_or_else(|_| line.to_string());
            }
            return line.to_string();
        }
        self.text(line)
    }

    /// Rewrite all strings of a JSON value in place; true if anything changed.
    fn value(&self, v: &mut Value) -> bool {
        match v {
            Value::String(s) => match self.rewrite(s, false) {
                Some(n) => {
                    *s = n;
                    true
                }
                None => false,
            },
            Value::Array(a) => a.iter_mut().fold(false, |ch, x| self.value(x) | ch),
            Value::Object(o) => o.iter_mut().fold(false, |ch, (_, x)| self.value(x) | ch),
            _ => false,
        }
    }

    /// Rewrite a Makefile-style dep-info file (`.d`), preserving `\ ` escapes
    /// and `# env-dep:` lines. Prefixes inside `# env-dep:` values are
    /// rewritten too: cargo compares those values with its own environment.
    pub fn dep_info(&self, contents: &str) -> String {
        let mut out = String::with_capacity(contents.len());
        for line in contents.split_inclusive('\n') {
            let dep_syntax = !line.starts_with("# env-dep:");
            match self.rewrite(line, dep_syntax) {
                Some(n) => out.push_str(&n),
                None => out.push_str(line),
            }
        }
        out
    }

    /// Rewrite every occurrence of a sandbox prefix in a string.
    pub fn text(&self, s: &str) -> String {
        self.rewrite(s, false).unwrap_or_else(|| s.to_string())
    }

    /// Core scan. `dep`: Makefile escaping (`\ ` is part of a path). Returns
    /// `None` when nothing matched.
    fn rewrite(&self, s: &str, dep: bool) -> Option<String> {
        if self.pairs.is_empty() {
            return None;
        }
        let mut pairs: Vec<(String, String)> = if dep {
            self.pairs
                .iter()
                .map(|(a, b)| (dep_escape(a), dep_escape(b)))
                .collect()
        } else {
            self.pairs.clone()
        };
        pairs.sort_by_key(|(a, _)| std::cmp::Reverse(a.len()));

        let mut out = String::with_capacity(s.len());
        let mut changed = false;
        // Active separator conversion for the rest of the current path token.
        let mut conv: Option<(char, char)> = None;
        let mut prev: Option<char> = None;
        let mut i = 0;
        while i < s.len() {
            let Some(c) = s[i..].chars().next() else {
                break;
            };
            let rest = &s[i + c.len_utf8()..];

            // ANSI colour sequence: copy through, it separates tokens.
            if c == '\x1b' && rest.starts_with('[') {
                let mut end = i + 2;
                for (off, ch) in s[i + 2..].char_indices() {
                    end = i + 2 + off + ch.len_utf8();
                    if ('@'..='~').contains(&ch) {
                        break;
                    }
                }
                out.push_str(&s[i..end]);
                i = end;
                prev = Some(' ');
                conv = None;
                continue;
            }

            // A match may be preceded by the verbatim marker `\\?\`.
            let start = if c == '\\' && s[i..].starts_with(r"\\?\") {
                i + 4
            } else {
                i
            };
            if prev.is_none_or(|p| !p.is_alphanumeric()) {
                let hit = pairs.iter().find_map(|(sb, cl)| {
                    let end = matches_at(s, start, sb)?;
                    // The prefix must end a path component, not a longer name.
                    let boundary = s[end..]
                        .chars()
                        .next()
                        .is_none_or(|n| !(n.is_alphanumeric() || n == '_' || n == '-' || n == '.'));
                    boundary.then_some((end, sb, cl))
                });
                if let Some((end, sb, cl)) = hit {
                    let followed_by_sep = s.as_bytes().get(end).is_some_and(|b| is_sep(*b));
                    if followed_by_sep {
                        // `C:\` + `\a` would double the separator.
                        out.push_str(cl.trim_end_matches(['/', '\\']));
                    } else {
                        out.push_str(cl);
                    }
                    conv = if self.client_windows {
                        Some(('/', '\\'))
                    } else if sb.contains('\\') {
                        Some(('\\', '/'))
                    } else {
                        None
                    };
                    changed = true;
                    prev = s[..end].chars().last();
                    i = end;
                    continue;
                }
            }

            if let Some((from, to)) = conv {
                let escaped_space = dep && c == ' ' && prev == Some('\\');
                let ends = !escaped_space
                    && (c.is_whitespace()
                        || matches!(c, '"' | '\'' | ')' | ',')
                        || (c == ':' && rest.chars().next().is_some_and(|d| d.is_ascii_digit())));
                if ends {
                    conv = None;
                    out.push(c);
                } else if c == from && !(dep && from == '\\' && rest.starts_with(' ')) {
                    out.push(to);
                    changed = true;
                } else {
                    out.push(c);
                }
            } else {
                out.push(c);
            }
            prev = Some(c);
            i += c.len_utf8();
        }
        changed.then_some(out)
    }
}

/// If `line` is a rustc artifact notification
/// (`{"artifact":"<path>","emit":"<kind>"}`), return `(path, emit)`.
///
/// Decided on the parsed JSON object only (CF-25): a text test for `"artifact"`
/// misses a key spelled with a JSON unicode escape for its first letter, which
/// a JSON parser (and so cargo) reads as the same key. A line that is not an object with string `artifact` and `emit`
/// members is not a notification.
pub fn artifact(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    if !t.starts_with('{') {
        return None;
    }
    let v: Value = serde_json::from_str(t).ok()?;
    let o = v.as_object()?;
    Some((
        o.get("artifact")?.as_str()?.to_string(),
        o.get("emit")?.as_str()?.to_string(),
    ))
}

/// Names from `# env-dep:NAME` / `# env-dep:NAME=VALUE` lines of a dep-info file.
pub fn env_deps(dep_info: &str) -> Vec<String> {
    dep_info
        .lines()
        .filter_map(|l| l.strip_prefix("# env-dep:"))
        .map(|rest| {
            rest.trim_end_matches('\r')
                .split('=')
                .next()
                .unwrap_or("")
                .to_string()
        })
        .filter(|n| !n.is_empty())
        .collect()
}

#[cfg(test)]
mod tests;
