//! Local, pinned esbuild transform adapter (ROADMAP section 2, first slice).
//!
//! One explicit source file goes through esbuild's stdin *transform* mode with
//! an explicit loader and target. There is no bundling, plugin, config file,
//! package resolution, download or network use. The caller names a trusted
//! local esbuild binary together with its exact version and BLAKE3 content
//! hash; both are verified before every run. The adapter never fetches a tool.
//!
//! The JavaScript result is published as one file, atomically: a temporary file
//! in the output directory is renamed over the output only after esbuild exited
//! with status 0. A tool failure or an infrastructure error leaves the previous
//! output untouched. An empty result is a valid result. The source map, when
//! requested, is inlined, so there is never a pair of files to publish.

use anyhow::{Context, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

mod run;
#[cfg(test)]
mod tests;

pub use run::{Cancelled, TimedOut};

/// Timeout of the `--version` probe.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest stderr kept; more is truncated with a note.
const MAX_DIAGNOSTICS: usize = 1024 * 1024;

/// How esbuild parses the source. Chosen by the caller, never inferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loader {
    Js,
    Jsx,
    Ts,
    Tsx,
}

impl Loader {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Js => "js",
            Self::Jsx => "jsx",
            Self::Ts => "ts",
            Self::Tsx => "tsx",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "js" => Self::Js,
            "jsx" => Self::Jsx,
            "ts" => Self::Ts,
            "tsx" => Self::Tsx,
            _ => return None,
        })
    }
}

/// ECMAScript output level: `esnext` or `es2015` to `es2024`. Engine targets
/// (`chrome100`, ...) and comma lists are not accepted in this slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Esnext,
    Es(u16),
}

impl Target {
    pub fn es(year: u16) -> anyhow::Result<Self> {
        ensure!(
            (2015..=2024).contains(&year),
            "unsupported ECMAScript year {year}; use 2015 to 2024 or esnext"
        );
        Ok(Self::Es(year))
    }

    pub fn parse(text: &str) -> anyhow::Result<Self> {
        if text == "esnext" {
            return Ok(Self::Esnext);
        }
        let year = text
            .strip_prefix("es")
            .filter(|y| y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|y| y.parse().ok());
        match year {
            Some(year) => Self::es(year),
            None => bail!("unsupported target `{text}`; use esnext or es2015 to es2024"),
        }
    }

    pub fn flag_value(self) -> String {
        match self {
            Self::Esnext => "esnext".to_string(),
            Self::Es(year) => format!("es{year}"),
        }
    }
}

/// Exact identity of an esbuild executable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolIdentity {
    /// The first line of `esbuild --version`, for example `0.25.12`.
    pub version: String,
    /// Lowercase hex BLAKE3 of the executable file's bytes.
    pub blake3: String,
}

/// An explicitly trusted local esbuild: absolute path plus the identity the
/// caller expects. [`TrustedTool::verify`] runs before every transform.
#[derive(Clone, Debug)]
pub struct TrustedTool {
    path: PathBuf,
    expected: ToolIdentity,
}

impl TrustedTool {
    pub fn new(path: &Path, version: &str, blake3: &str) -> anyhow::Result<Self> {
        ensure!(
            path.is_absolute(),
            "the esbuild path must be absolute: {}",
            path.display()
        );
        ensure!(
            !version.is_empty()
                && version.len() <= 64
                && version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'),
            "invalid esbuild version string"
        );
        ensure!(
            blake3.len() == 64
                && blake3
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "the esbuild content hash must be 64 lowercase hex characters (BLAKE3)"
        );
        Ok(Self {
            path: path.to_path_buf(),
            expected: ToolIdentity {
                version: version.to_string(),
                blake3: blake3.to_string(),
            },
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn expected(&self) -> &ToolIdentity {
        &self.expected
    }

    /// Hash first, so a swapped binary is never executed; then compare the
    /// version it reports. A check immediately before the run cannot rule out
    /// a replacement between the check and the spawn; the tool must live in a
    /// directory only the user can write.
    pub fn verify(&self) -> anyhow::Result<()> {
        let hash = file_hash(&self.path)?;
        ensure!(
            hash == self.expected.blake3,
            "esbuild content hash mismatch: expected {}, found {}",
            short(&self.expected.blake3),
            short(&hash)
        );
        let version = probe_version(&self.path)?;
        ensure!(
            version == self.expected.version,
            "esbuild version mismatch: expected {}, found {version}",
            self.expected.version
        );
        Ok(())
    }
}

/// Observe the identity of a binary. For pinning workflows and tests; the
/// transform itself only ever compares against an explicit expectation.
pub fn identify(path: &Path) -> anyhow::Result<ToolIdentity> {
    ensure!(
        path.is_absolute(),
        "the esbuild path must be absolute: {}",
        path.display()
    );
    Ok(ToolIdentity {
        blake3: file_hash(path)?,
        version: probe_version(path)?,
    })
}

fn short(hash: &str) -> &str {
    &hash[..hash.len().min(12)]
}

fn file_hash(path: &Path) -> anyhow::Result<String> {
    let file =
        std::fs::File::open(path).with_context(|| format!("open esbuild {}", path.display()))?;
    ensure!(file.metadata()?.is_file(), "esbuild is not a regular file");
    let mut hasher = blake3::Hasher::new();
    hasher
        .update_reader(file)
        .with_context(|| format!("read esbuild {}", path.display()))?;
    Ok(hasher.finalize().to_hex().to_string())
}

fn probe_version(path: &Path) -> anyhow::Result<String> {
    let mut cmd = tool_command(path);
    cmd.arg("--version");
    let out =
        run::run_bounded(cmd, None, PROBE_TIMEOUT, 4096, 4096).context("esbuild --version")?;
    ensure!(out.status.success(), "esbuild --version failed");
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().next().unwrap_or("").trim().to_string())
}

/// The only environment a tool run sees: empty, except `SystemRoot` on Windows
/// (process start needs it).
fn child_env() -> Vec<(&'static str, std::ffi::OsString)> {
    #[cfg(windows)]
    {
        let mut env = Vec::new();
        if let Some(root) = std::env::var_os("SystemRoot") {
            env.push(("SystemRoot", root));
        }
        env
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

fn tool_command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.env_clear();
    for (name, value) in child_env() {
        cmd.env(name, value);
    }
    cmd
}
/// One transform: a source file in, one JavaScript file out.
#[derive(Clone, Debug)]
pub struct Transform<'a> {
    pub source: &'a Path,
    pub loader: Loader,
    pub target: Target,
    /// Append an inline source map to the single output file.
    pub inline_sourcemap: bool,
    pub output: &'a Path,
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub timeout: Duration,
    pub max_source_bytes: usize,
    pub max_output_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(60),
            max_source_bytes: 16 * 1024 * 1024,
            max_output_bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// esbuild exited 0 and the output was published. `diagnostics` holds its
    /// stderr (warnings), `bytes` the size of the output, which may be zero.
    Published { bytes: usize, diagnostics: String },
    /// esbuild exited non-zero. Nothing was published; the previous output is
    /// untouched. `code` is its exit status (`None` if killed by a signal).
    ToolFailed {
        code: Option<i32>,
        diagnostics: String,
    },
}

/// The fixed esbuild arguments of a transform. Nothing else is ever passed.
pub fn transform_args(request: &Transform<'_>, sourcefile: &str) -> Vec<String> {
    let mut args = vec![
        format!("--loader={}", request.loader.as_str()),
        format!("--target={}", request.target.flag_value()),
        format!("--sourcefile={sourcefile}"),
        "--color=false".to_string(),
    ];
    if request.inline_sourcemap {
        args.push("--sourcemap=inline".to_string());
    }
    args
}

/// Decode a 64-character lowercase hex BLAKE3 digest.
pub fn parse_blake3_hex(text: &str) -> anyhow::Result<[u8; 32]> {
    ensure!(
        text.len() == 64
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "the esbuild content hash must be 64 lowercase hex characters (BLAKE3)"
    );
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .context("invalid hex in esbuild content hash")?;
    }
    Ok(out)
}

#[derive(Debug, PartialEq, Eq)]
pub enum BytesOutcome {
    /// esbuild exited 0; `output` holds the JS bytes (may be empty).
    Published {
        output: Vec<u8>,
        diagnostics: String,
    },
    /// esbuild exited non-zero.
    ToolFailed {
        code: Option<i32>,
        diagnostics: String,
    },
}

/// Validate a bare UTF-8 sourcefile name (no directories, drive letters or control chars).
pub fn validate_sourcefile(name: &str) -> anyhow::Result<()> {
    ensure!(!name.is_empty(), "the source file name must not be empty");
    ensure!(
        name != "." && name != "..",
        "the source file name must not be relative"
    );
    ensure!(
        !name.contains('/') && !name.contains('\\') && !name.contains(':'),
        "the source file name must be a file name only"
    );
    ensure!(
        !name.chars().any(char::is_control),
        "the source file name contains control characters"
    );
    Ok(())
}

/// Verify the output path cannot overwrite the source or tool executable.
pub fn check_output_target(source: &Path, output: &Path, tool: &Path) -> anyhow::Result<()> {
    let request = Transform {
        source,
        loader: Loader::Js,
        target: Target::Esnext,
        inline_sourcemap: false,
        output,
    };
    check_paths(&request, tool)
}

/// Read a regular source file up to `max_bytes`, returning its validated basename and bytes.
pub fn read_source_bytes(source: &Path, max_bytes: usize) -> anyhow::Result<(String, Vec<u8>)> {
    let sourcefile = source_name(source)?;
    let file =
        std::fs::File::open(source).with_context(|| format!("read source {}", source.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "the source is not a regular file"
    );
    // The metadata size can change before the read, so the read itself is capped.
    let bytes = read_capped(file, max_bytes)
        .with_context(|| format!("read source {}", source.display()))?;
    Ok((sourcefile, bytes))
}

/// Atomically publish transformed bytes to `output`.
pub fn publish_output(output: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    run::publish_atomic(output, bytes)
}

/// Input specification for an in-memory stdin transform.
#[derive(Clone, Debug)]
pub struct BytesTransform<'a> {
    pub source: Vec<u8>,
    pub sourcefile: &'a str,
    pub loader: Loader,
    pub target: Target,
    pub inline_sourcemap: bool,
}

/// Run an in-memory stdin transform with optional cancellation (no disk writes).
pub fn transform_bytes(
    tool: &TrustedTool,
    request: BytesTransform<'_>,
    limits: &Limits,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> anyhow::Result<BytesOutcome> {
    validate_sourcefile(request.sourcefile)?;
    ensure!(
        request.source.len() <= limits.max_source_bytes,
        "the source is larger than {} bytes",
        limits.max_source_bytes
    );
    tool.verify()?;
    let args = transform_args(
        &Transform {
            source: Path::new(request.sourcefile),
            loader: request.loader,
            target: request.target,
            inline_sourcemap: request.inline_sourcemap,
            output: Path::new(""),
        },
        request.sourcefile,
    );
    let mut cmd = tool_command(tool.path());
    cmd.args(&args);
    let out = run::run_bounded_cancellable(
        cmd,
        Some(request.source),
        limits.timeout,
        limits.max_output_bytes,
        MAX_DIAGNOSTICS,
        cancel,
    )
    .context("run esbuild")?;
    let diagnostics = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() {
        return Ok(BytesOutcome::ToolFailed {
            code: out.status.code(),
            diagnostics,
        });
    }
    Ok(BytesOutcome::Published {
        output: out.stdout,
        diagnostics,
    })
}

/// Run the transform without a cache.
pub fn transform(
    tool: &TrustedTool,
    request: &Transform<'_>,
    limits: &Limits,
) -> anyhow::Result<Outcome> {
    check_paths(request, tool.path())?;
    let (sourcefile, source) = read_source_bytes(request.source, limits.max_source_bytes)?;
    match transform_bytes(
        tool,
        BytesTransform {
            source,
            sourcefile: &sourcefile,
            loader: request.loader,
            target: request.target,
            inline_sourcemap: request.inline_sourcemap,
        },
        limits,
        None,
    )? {
        BytesOutcome::Published {
            output,
            diagnostics,
        } => {
            run::publish_atomic(request.output, &output)?;
            Ok(Outcome::Published {
                bytes: output.len(),
                diagnostics,
            })
        }
        BytesOutcome::ToolFailed { code, diagnostics } => {
            Ok(Outcome::ToolFailed { code, diagnostics })
        }
    }
}
/// The name recorded in diagnostics and the source map: the file name only, so
/// the output does not depend on where the checkout lives.
fn source_name(source: &Path) -> anyhow::Result<String> {
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .context("the source needs a UTF-8 file name")?;
    validate_sourcefile(name)?;
    Ok(name.to_string())
}

/// Read at most `max` bytes; one more byte is an error, not a truncation.
fn read_capped(reader: impl std::io::Read, max: usize) -> anyhow::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    reader
        .take((max as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= max, "the source is larger than {max} bytes");
    Ok(bytes)
}

/// Whether two existing paths are one file: the same canonical path (this
/// resolves symlinks and, on Windows, case) or, on Unix, the same device and
/// inode (hardlinks). Windows hardlinks to the same file are not detected: std
/// offers no stable file identity there.
fn same_file(a: &Path, b: &Path) -> bool {
    let (Ok(ca), Ok(cb)) = (a.canonicalize(), b.canonicalize()) else {
        return false;
    };
    ca == cb || same_inode(&ca, &cb)
}

#[cfg(unix)]
fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_inode(_: &Path, _: &Path) -> bool {
    false
}
fn check_paths(request: &Transform<'_>, tool: &Path) -> anyhow::Result<()> {
    let name = request
        .output
        .file_name()
        .context("the output needs a file name")?;
    let parent = match request.output.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent = parent
        .canonicalize()
        .with_context(|| format!("output directory {}", parent.display()))?;
    ensure!(parent.is_dir(), "the output directory is not a directory");
    let target = parent.join(name);
    // The output is replaced by rename, but it must still never name the
    // source or the tool, directly or through a link. A not yet existing
    // output cannot alias anything, except by its lexical path.
    for (what, path) in [("source", request.source), ("tool", tool)] {
        let lexical = path.canonicalize().is_ok_and(|p| p == target);
        ensure!(
            !lexical && !same_file(path, &target),
            "the output would overwrite the {what}"
        );
    }
    Ok(())
}
