//! Verified inputs for the opt-in Windows MSVC executable-linking profile.
use crate::proto::BlobHash;
use anyhow::{Context, Result, ensure};
use std::io::Read;
use std::path::{Path, PathBuf};

mod coff;

pub const TARGET: &str = "x86_64-pc-windows-msvc";
const MAX_FILES: usize = 4096;
const MAX_FILE: u64 = 512 * 1024 * 1024;
const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Paths are resolved locally. Only `fingerprint` may be sent to another node.
#[derive(Clone, Debug)]
pub struct Profile {
    pub fingerprint: BlobHash,
    pub linker: PathBuf,
    library_dirs: Vec<PathBuf>,
    native_hashes: std::collections::HashSet<BlobHash>,
}

/// Resolve this installation without accepting executable/search paths from a job.
pub fn discover(rustc: &Path) -> Result<Profile> {
    ensure!(cfg!(windows), "executable linking requires Windows MSVC");
    #[cfg(windows)]
    {
        // These variables can change how rustc discovers/executes a linker.
        for name in ["LINK", "_LINK_", "LIB", "LIBPATH", "RUSTC_BOOTSTRAP"] {
            ensure!(
                std::env::var_os(name).is_none(),
                "unsupported linker environment"
            );
        }
        let version = crate::toolchain::query(rustc)?;
        ensure!(
            version.host == TARGET && version.release == "1.100.0",
            "unsupported linking compiler"
        );
        let sysroot = rustc
            .parent()
            .and_then(Path::parent)
            .context("direct rustc path required")?;
        let linker = sysroot.join(format!("lib/rustlib/{TARGET}/bin/rust-lld.exe"));
        ensure!(linker.is_file(), "bundled rust-lld unavailable");
        let tool =
            find_msvc_tools::find_tool(TARGET, "link.exe").context("MSVC tools unavailable")?;
        let lib = tool
            .env()
            .into_iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("LIB"))
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var_os("LIB"))
            .context("MSVC library search roots unavailable")?;
        // Discovery appends an empty inherited LIB entry. Exclude cwd from both
        // local and remote profiles by supplying only the discovered absolute roots.
        let library_dirs: Vec<_> = std::env::split_paths(&lib)
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        ensure!(
            !library_dirs.is_empty() && library_dirs.len() <= 8,
            "unsupported library search roots"
        );
        let mut roots = vec![
            sysroot.join("bin"),
            sysroot.join(format!("lib/rustlib/{TARGET}/bin")),
            sysroot.join(format!("lib/rustlib/{TARGET}/lib")),
        ];
        roots.extend(library_dirs.iter().cloned());
        let (fingerprint, native_hashes) = scan(&roots)?;
        Ok(Profile {
            fingerprint,
            linker,
            library_dirs,
            native_hashes,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = rustc;
        anyhow::bail!("executable linking requires Windows MSVC")
    }
}

impl Profile {
    /// Force the verified search order before rustc's platform defaults.
    pub fn args(&self) -> Vec<String> {
        self.library_dirs
            .iter()
            .map(|p| format!("-Lnative={}", p.display()))
            .collect()
    }
    pub fn configure(&self, command: &mut std::process::Command) -> Result<()> {
        command.env("LIB", std::env::join_paths(&self.library_dirs)?);
        command
            .env_remove("LIBPATH")
            .env_remove("LINK")
            .env_remove("_LINK_");
        Ok(())
    }
    pub fn matches_linker(&self, path: &str) -> bool {
        Path::new(path)
            .canonicalize()
            .ok()
            .zip(self.linker.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
    }
}

// Names and root order matter, physical installation paths do not. Hash fresh
// contents; a timestamp-only cache would allow same-size replacement libraries.
#[cfg(test)]
fn fingerprint(roots: &[PathBuf]) -> Result<BlobHash> {
    scan(roots).map(|(hash, _)| hash)
}

#[cfg(any(windows, test))]
fn scan(roots: &[PathBuf]) -> Result<(BlobHash, std::collections::HashSet<BlobHash>)> {
    let mut native_hashes = std::collections::HashSet::new();
    let mut hash = blake3::Hasher::new();
    hash.update(b"crabfarm-msvc-link-profile-v1\0");
    let mut count = 0;
    let mut bytes = 0u64;
    for root in roots {
        ensure!(root.is_absolute(), "relative profile root");
        let metadata = std::fs::symlink_metadata(root)?;
        ensure!(
            metadata.is_dir() && !is_link(&metadata),
            "aliased profile root"
        );
        let mut files = Vec::new();
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            let path = entry.path();
            let extension = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !matches!(extension.as_str(), "lib" | "rlib" | "rmeta" | "exe" | "dll") {
                continue;
            }
            let metadata = entry.metadata()?;
            ensure!(
                metadata.is_file() && !is_link(&std::fs::symlink_metadata(&path)?),
                "aliased profile file"
            );
            files.push(path);
            count += 1;
            ensure!(count <= MAX_FILES, "too many profile files");
        }
        ensure!(!files.is_empty(), "empty profile root");
        files.sort_by_key(|p| p.file_name().unwrap().to_ascii_lowercase());
        hash.update(&(files.len() as u64).to_le_bytes());
        for path in files {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .context("non-UTF8 profile file")?
                .to_ascii_lowercase();
            hash.update(&(name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            let mut file = std::fs::File::open(&path)?;
            let before = file.metadata()?;
            ensure!(before.len() <= MAX_FILE, "profile file too large");
            let mut file_hash = blake3::Hasher::new();
            let mut buffer = [0u8; 65536];
            let mut read = 0u64;
            loop {
                let n = file.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                read += n as u64;
                bytes += n as u64;
                ensure!(
                    read <= MAX_FILE && bytes <= MAX_BYTES,
                    "profile exceeds byte limit"
                );
                file_hash.update(&buffer[..n]);
            }
            let after = file.metadata()?;
            ensure!(
                read == before.len()
                    && after.len() == before.len()
                    && after.modified()? == before.modified()?,
                "profile changed during verification"
            );
            let digest = BlobHash(*file_hash.finalize().as_bytes());
            if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("lib") || s.eq_ignore_ascii_case("rlib"))
            {
                native_hashes.insert(digest);
            }
            hash.update(&digest.0);
        }
    }
    Ok((BlobHash(*hash.finalize().as_bytes()), native_hashes))
}

#[cfg(any(windows, test))]
fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// The deliberately small first executable profile. This checks original
/// structured args, before the executor adds its own remaps and native roots.
pub fn eligible_args(args: &[crate::proto::Arg]) -> bool {
    use crate::proto::Arg;
    let strings = crate::rustc_args::render_args(args, &|p| p.path.clone());
    let mut types = Vec::new();
    let mut emits = Vec::new();
    let mut test = false;
    let mut target = false;
    let mut linker = 0;
    let mut link_args = Vec::new();
    let mut input = false;
    let mut i = 0;
    while i < strings.len() {
        if strings[i] == "--test" {
            test = true;
            i += 1;
            continue;
        }
        let Ok(token) = crate::rustc_args::parse_flag(&strings, i) else {
            return false;
        };
        let Some(token) = token else {
            if strings[i].starts_with('-') || input {
                return false;
            }
            input = true;
            i += 1;
            continue;
        };
        let value = token.value.as_str();
        match token.name {
            "--target" => {
                if value != TARGET || target {
                    return false;
                }
                target = true;
            }
            "--crate-type" => types.extend(value.split(',').map(str::to_owned)),
            "--emit" => {
                if value.split(',').any(|v| !matches!(v, "dep-info" | "link")) {
                    return false;
                }
                emits.extend(value.split(',').map(str::to_owned));
            }
            "-C" => {
                let Some((key, val)) = value.split_once('=') else {
                    return false;
                };
                match key {
                    "linker" => {
                        // A peer must replace this with its independently verified linker.
                        if !args[i..i + token.original.len()].iter().any(|arg| {
                            matches!(arg, Arg::PrefixedPath { path, .. } if path.path.rsplit(['/', '\\']).next().is_some_and(|name| name.eq_ignore_ascii_case("rust-lld.exe")))
                        }) { return false; }
                        linker += 1;
                    }
                    "link-arg" => link_args.push(val.to_owned()),
                    "debuginfo" if val == "0" => {}
                    "opt-level" if matches!(val, "0" | "1" | "2" | "3" | "s" | "z") => {}
                    "debug-assertions" | "overflow-checks"
                        if matches!(val, "yes" | "no" | "on" | "off") => {}
                    "codegen-units" if val.parse::<u16>().is_ok_and(|n| n > 0) => {}
                    "panic" if matches!(val, "abort" | "unwind") => {}
                    "strip" if matches!(val, "none" | "debuginfo" | "symbols") => {}
                    "embed-bitcode" if matches!(val, "yes" | "no") => {}
                    "lto" if matches!(val, "off" | "no") => {}
                    "metadata" | "extra-filename"
                        if !val.is_empty()
                            && val
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') => {}
                    _ => return false,
                }
            }
            "-L" if value.starts_with("dependency=") => {}
            "--extern" => {
                // Require an explicit mapped ordinary Rust artifact, never a
                // name-only lookup or a host-loaded proc-macro library.
                if !args[i..i + token.original.len()].iter().any(|arg| {
                    matches!(arg, Arg::PrefixedPath { prefix, path }
                        if prefix.contains('=') && is_rust_dependency(path))
                }) {
                    return false;
                }
            }
            "--crate-name" | "--edition" | "--cfg" | "--check-cfg" | "--error-format"
            | "--json" | "--color" | "--cap-lints" | "--out-dir" | "--diagnostic-width" | "-A"
            | "-W" | "-D" | "-F" | "--force-warn" => {}
            _ => return false,
        }
        i += token.original.len();
    }
    if types.is_empty() {
        types.push("bin".into());
    }
    link_args.sort();
    input
        && target
        && linker == 1
        && types.len() == 1
        && (types[0] == "bin" || (test && matches!(types[0].as_str(), "lib" | "rlib")))
        && emits.iter().any(|e| e == "link")
        && emits.iter().any(|e| e == "dep-info")
        && link_args == ["/Brepro", "/DEBUG:NONE"]
}

/// Verify the libraries actually opened by lld, including source-level link
/// attributes and default libraries. Inspect the bounded archive without unpacking.
pub fn verify_archive(profile: &Profile, archive: &Path, sandbox: &Path) -> Result<()> {
    verify_archive_with_dependencies(profile, archive, sandbox, &[])
}

/// Only content-addressed rlibs from the verified dependency closure may extend
/// the installation's library allow-list. Never allow arbitrary sandbox `.lib`s.
pub fn verify_archive_with_dependencies(
    profile: &Profile,
    archive: &Path,
    sandbox: &Path,
    dependencies: &[crate::proto::InputFile],
) -> Result<()> {
    let rust_hashes: std::collections::HashSet<_> = dependencies
        .iter()
        .filter(|input| input.path.path.ends_with(".rlib"))
        .map(|input| input.hash)
        .collect();
    let file = std::fs::File::open(archive).context("missing linker reproduction archive")?;
    ensure!(
        file.metadata()?.len() <= MAX_BYTES,
        "link archive exceeds size limit"
    );
    // Bound extended names/PAX records before tar allocates them.
    let mut preflight = tar::Archive::new(file.try_clone()?);
    for (index, entry) in preflight.entries()?.raw(true).enumerate() {
        let entry = entry?;
        ensure!(index < MAX_FILES, "too many link archive records");
        let kind = entry.header().entry_type();
        if kind.is_gnu_longname()
            || kind.is_gnu_longlink()
            || kind.is_pax_global_extensions()
            || kind.is_pax_local_extensions()
        {
            ensure!(entry.size() <= 8192, "oversized link archive metadata");
        } else {
            ensure!(entry.size() <= MAX_FILE, "oversized link archive input");
        }
    }
    use std::io::{Seek, SeekFrom};
    let mut file = file;
    file.seek(SeekFrom::Start(0))?;
    let mut archive = tar::Archive::new(file);
    let sandbox =
        crate::proto::ClientPath::from_local(sandbox, sandbox).context("invalid sandbox root")?;
    let mut total = 0u64;
    let mut count = 0;
    let mut libraries = 0;
    let mut objects = 0;
    for entry in archive.entries()? {
        let mut entry = entry?;
        count += 1;
        ensure!(
            count <= MAX_FILES && entry.header().entry_type().is_file(),
            "unexpected link archive entry"
        );
        let path = entry.path()?.to_string_lossy().into_owned();
        let size = entry.size();
        total = total
            .checked_add(size)
            .context("link archive size overflow")?;
        ensure!(
            size <= MAX_FILE && total <= MAX_BYTES,
            "link archive entry exceeds budget"
        );
        if path == "repro/response.txt" {
            continue;
        }
        let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        if matches!(extension.as_str(), "lib" | "rlib") {
            let mut hash = blake3::Hasher::new();
            let mut buffer = [0u8; 65536];
            loop {
                let n = entry.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
            let digest = BlobHash(*hash.finalize().as_bytes());
            ensure!(
                profile.native_hashes.contains(&digest)
                    || (extension == "rlib" && rust_hashes.contains(&digest)),
                "linker read an unverified library"
            );
            libraries += 1;
        } else if matches!(extension.as_str(), "o" | "obj") {
            let suffix = path
                .strip_prefix("repro/")
                .context("unexpected link archive root")?;
            let (drive, rest) = suffix.split_once('/').context("invalid object path")?;
            ensure!(drive.len() == 1, "invalid object drive");
            let original = crate::proto::ClientPath::parse(
                crate::proto::PathStyle::Windows,
                &format!("{drive}:/{rest}"),
            )
            .context("invalid object path")?;
            ensure!(
                original.starts_with(&sandbox),
                "linker read an object outside its sandbox"
            );
            objects += 1;
        } else {
            anyhow::bail!("unverified linker input kind");
        }
    }
    ensure!(
        libraries > 0 && objects > 0,
        "incomplete linker reproduction archive"
    );
    Ok(())
}

/// Deliberately case-sensitive: these are rustc's ordinary output extensions.
pub fn is_rust_dependency(path: &crate::proto::ClientPath) -> bool {
    path.path.ends_with(".rlib") || path.path.ends_with(".rmeta")
}

/// Reject bundled native objects/archives, thin archives and unfamiliar member
/// formats. Ordinary rustc rlibs contain metadata and Rust codegen-unit objects.
/// Codegen objects must be bounded standard AMD64 COFF without nonempty linker
/// directives. This does not establish provenance or a complete native closure.
pub fn verify_rust_rlib(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() as u64 <= MAX_FILE, "rlib exceeds size limit");
    ensure!(bytes.starts_with(b"!<arch>\n"), "unsupported Rust archive");
    let mut offset = 8usize;
    let mut names = &b""[..];
    let mut metadata = false;
    let mut names_seen = false;
    let mut members = std::collections::HashSet::new();
    let mut count = 0;
    while offset < bytes.len() {
        count += 1;
        ensure!(count <= MAX_FILES, "too many Rust archive members");
        let header = bytes
            .get(offset..offset + 60)
            .context("truncated rlib header")?;
        ensure!(&header[58..] == b"`\n", "invalid rlib header");
        let size_field = std::str::from_utf8(&header[48..58])?.trim();
        ensure!(
            !size_field.is_empty() && size_field.bytes().all(|b| b.is_ascii_digit()),
            "invalid rlib member size"
        );
        let size: usize = size_field.parse()?;
        offset += 60;
        let end = offset.checked_add(size).context("rlib size overflow")?;
        let data = bytes.get(offset..end).context("truncated rlib member")?;
        let raw = std::str::from_utf8(&header[..16])?.trim();
        if raw == "//" {
            ensure!(!names_seen && size <= 1024 * 1024, "invalid rlib names");
            names_seen = true;
            names = data;
        } else if !matches!(raw, "/" | "/SYM64/") {
            let name = if let Some(index) = raw.strip_prefix('/') {
                let index: usize = index.parse()?;
                ensure!(
                    index == 0
                        || names.get(index.wrapping_sub(1)) == Some(&0)
                        || (index >= 2 && names.get(index - 2..index) == Some(b"/\n")),
                    "invalid rlib name boundary"
                );
                let tail = names.get(index..).context("invalid rlib name offset")?;
                // COFF long names are NUL-terminated; GNU archives use `/\n`.
                let tail = &tail[..tail.len().min(4098)];
                let length = tail
                    .iter()
                    .position(|b| *b == 0)
                    .or_else(|| tail.windows(2).position(|w| w == b"/\n"))
                    .context("invalid rlib name")?;
                std::str::from_utf8(&tail[..length])?
            } else {
                raw.strip_suffix('/').unwrap_or(raw)
            };
            ensure!(
                !name.is_empty()
                    && name.len() <= 4096
                    && !name.contains(['/', '\\', '\0'])
                    && name != "."
                    && name != "..",
                "invalid rlib member path"
            );
            ensure!(members.insert(name), "duplicate rlib member");
            if name == "lib.rmeta" {
                ensure!(!metadata, "duplicate rlib metadata");
                metadata = true;
            } else if name != "lib.rmeta-link" {
                ensure!(
                    name.ends_with(".rcgu.o"),
                    "bundled native or unsupported rlib member"
                );
                coff::verify(data)?;
            }
        }
        offset = end.checked_add(size % 2).context("rlib size overflow")?;
        ensure!(offset <= bytes.len(), "truncated rlib padding");
        ensure!(
            size.is_multiple_of(2) || bytes.get(end) == Some(&b'\n'),
            "invalid rlib padding"
        );
    }
    ensure!(metadata, "missing rlib metadata");
    Ok(())
}

#[cfg(test)]
mod tests;
