//! `crabfarm path add|remove`: the user PATH on Windows (HKCU `Environment`),
//! a printed shell line elsewhere. The edit logic works on a backend trait so
//! tests use an in-memory fake; only [`RegistryEnv`] touches the registry.

use std::path::Path;

/// The stored user PATH and its registry type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathValue {
    pub value: String,
    /// REG_EXPAND_SZ (the usual type) rather than REG_SZ.
    pub expand: bool,
}

pub trait EnvBackend {
    fn read(&self) -> anyhow::Result<Option<PathValue>>;
    fn write(&mut self, v: &PathValue) -> anyhow::Result<()>;
    /// Tell running programs the environment changed.
    fn broadcast(&mut self);
    /// `%VAR%` references replaced by their values, for COMPARING entries
    /// only: what is written is never expanded. The default expands nothing.
    fn expand(&self, entry: &str) -> String {
        entry.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Changed,
    Unchanged,
}

/// Windows paths compare case-insensitively and ignore a trailing separator.
fn norm(entry: &str) -> String {
    entry
        .trim()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

/// A value with an embedded NUL cannot be represented once read as text;
/// writing it back would cut it, so such a PATH is refused, never rewritten.
fn refuse_nul(value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !value.contains('\0'),
        "the user PATH contains an embedded NUL character; not touching it (a rewrite would cut it)"
    );
    Ok(())
}

/// Append `dir` unless it is already an entry (compared with `%VAR%`
/// references expanded, so `%LOCALAPPDATA%\Programs\crabfarm` counts). Everything
/// else in the value stays byte for byte as it was, and the registry type is
/// kept (a new value is REG_EXPAND_SZ, like the one Windows creates).
pub fn add(backend: &mut dyn EnvBackend, dir: &str) -> anyhow::Result<Change> {
    let current = backend.read()?;
    let (value, expand) = match &current {
        Some(v) => (v.value.as_str(), v.expand),
        None => ("", true),
    };
    refuse_nul(value)?;
    refuse_nul(dir)?;
    if has_entry(&*backend, value, dir) {
        return Ok(Change::Unchanged);
    }
    let new = if value.trim().is_empty() {
        dir.to_string()
    } else if value.ends_with(';') {
        // Keep the closing separator too: `remove` then restores the stored
        // text exactly, which a value that ended with `;` (the Windows default
        // for many user PATHs) needs (CF-29).
        format!("{value}{dir};")
    } else {
        format!("{value};{dir}")
    };
    backend.write(&PathValue { value: new, expand })?;
    backend.broadcast();
    Ok(Change::Changed)
}

fn has_entry(backend: &dyn EnvBackend, value: &str, dir: &str) -> bool {
    let want = norm(&backend.expand(dir));
    value
        .split(';')
        .any(|e| norm(e) == norm(dir) || norm(&backend.expand(e)) == want)
}

/// Opt-in dispatcher integration must precede Rustup rather than append to PATH.
pub fn prepend(backend: &mut dyn EnvBackend, dir: &str) -> anyhow::Result<Change> {
    let current = backend.read()?.unwrap_or(PathValue {
        value: String::new(),
        expand: true,
    });
    refuse_nul(&current.value)?;
    refuse_nul(dir)?;
    if current
        .value
        .split(';')
        .next()
        .is_some_and(|e| norm(&backend.expand(e)) == norm(dir))
    {
        return Ok(Change::Unchanged);
    }
    let kept = current
        .value
        .split(';')
        .filter(|e| norm(&backend.expand(e)) != norm(dir))
        .collect::<Vec<_>>()
        .join(";");
    let value = if kept.is_empty() {
        dir.into()
    } else {
        format!("{dir};{kept}")
    };
    backend.write(&PathValue {
        value,
        expand: current.expand,
    })?;
    backend.broadcast();
    Ok(Change::Changed)
}

/// Whether the stored PATH has `dir` as an entry (the comparison of [`add`]).
pub fn contains(backend: &dyn EnvBackend, dir: &str) -> anyhow::Result<bool> {
    Ok(backend
        .read()?
        .is_some_and(|v| has_entry(backend, &v.value, dir)))
}

/// Remove the entries equal to `dir` and nothing else.
pub fn remove(backend: &mut dyn EnvBackend, dir: &str) -> anyhow::Result<Change> {
    let Some(current) = backend.read()? else {
        return Ok(Change::Unchanged);
    };
    refuse_nul(&current.value)?;
    let kept: Vec<&str> = current
        .value
        .split(';')
        .filter(|e| norm(e) != norm(dir))
        .collect();
    if kept.len() == current.value.split(';').count() {
        return Ok(Change::Unchanged);
    }
    backend.write(&PathValue {
        value: kept.join(";"),
        expand: current.expand,
    })?;
    backend.broadcast();
    Ok(Change::Changed)
}

/// The line a user adds to a shell profile on macOS and Linux.
pub fn shell_line(dir: &Path) -> String {
    format!("export PATH=\"{}:$PATH\"", dir.display())
}

#[cfg(windows)]
pub struct RegistryEnv;

#[cfg(windows)]
impl EnvBackend for RegistryEnv {
    fn read(&self) -> anyhow::Result<Option<PathValue>> {
        Ok(
            crate::winreg::read_str("Environment", "Path")?.map(|v| PathValue {
                value: v.value,
                expand: v.expand,
            }),
        )
    }
    fn write(&mut self, v: &PathValue) -> anyhow::Result<()> {
        crate::winreg::write_str(
            "Environment",
            "Path",
            &crate::winreg::StrValue {
                value: v.value.clone(),
                expand: v.expand,
            },
        )
    }
    fn broadcast(&mut self) {
        crate::winreg::broadcast_environment_change();
    }
    fn expand(&self, entry: &str) -> String {
        crate::winreg::expand_env(entry)
    }
}

#[cfg(test)]
pub mod tests;
