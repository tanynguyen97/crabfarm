//! Compiler identity resolution and cached version probes.

use super::passthrough;
use crate::proto::ToolchainId;
use crate::toolchain;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

// ------------------------------------------------------------ toolchain id

fn rustc_cache_key(rustc: &str, cwd: &Path) -> Option<String> {
    let path = resolve_in_path(rustc)?;
    let meta = std::fs::metadata(&path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let rustup = std::env::var("RUSTUP_TOOLCHAIN").unwrap_or_default();
    // A rustup proxy picks the toolchain from the environment, and without
    // RUSTUP_TOOLCHAIN from the directory.
    let dir = if rustup.is_empty() {
        cwd.to_string_lossy().into_owned()
    } else {
        String::new()
    };
    let text = format!("{}|{}|{}|{rustup}|{dir}", path.display(), meta.len(), mtime);
    Some(blake3::hash(text.as_bytes()).to_hex().to_string())
}

fn resolve_in_path(rustc: &str) -> Option<PathBuf> {
    let p = Path::new(rustc);
    if p.components().count() > 1 || p.is_absolute() {
        return Some(p.to_path_buf());
    }
    let exts: &[&str] = if cfg!(windows) {
        &["exe", "cmd", "bat"]
    } else {
        &[""]
    };
    for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
        for ext in exts {
            let mut c = dir.join(rustc);
            if !ext.is_empty() {
                c.set_extension(ext);
            }
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

/// `rustc -vV` of this compiler, cached on disk so the next invocations of the
/// same build do not spawn it again.
pub(super) fn toolchain_id(rustc: &str, data_dir: &Path, cwd: &Path) -> Option<ToolchainId> {
    let key = rustc_cache_key(rustc, cwd)?;
    let file = data_dir.join("rustc-id").join(&key);
    if let Ok(text) = std::fs::read_to_string(&file)
        && let Ok(id) = toolchain::parse_version_verbose(&text)
    {
        return Some(id);
    }
    let out = capture_version(rustc, &[]).ok()?;
    store_version(&file, &out);
    toolchain::parse_version_verbose(&out).ok()
}

fn capture_version(rustc: &str, extra: &[String]) -> std::io::Result<String> {
    let mut cmd = Command::new(rustc);
    if extra.is_empty() {
        cmd.arg("-vV");
    } else {
        cmd.args(extra);
    }
    cmd.stdin(Stdio::null()).stderr(Stdio::inherit());
    let out = cmd.output()?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn store_version(file: &Path, text: &str) {
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = file.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, file);
    }
}

/// `rustc -vV` goes straight through; its output also fills the cache that
/// later invocations read.
pub(super) fn version_probe(rustc: &str, args: &[String], data_dir: &Path) -> i32 {
    if args == ["-vV"] {
        let cwd = std::env::current_dir().unwrap_or_default();
        if let (Some(key), Ok(out)) = (rustc_cache_key(rustc, &cwd), capture_version(rustc, &[])) {
            if toolchain::parse_version_verbose(&out).is_ok() {
                store_version(&data_dir.join("rustc-id").join(key), &out);
            }
            let _ = std::io::stdout().write_all(out.as_bytes());
            return 0;
        }
    }
    passthrough(rustc, args)
}
