//! Local-only validation identity, using the production discovery implementation.
use anyhow::{Context, Result};
use std::path::Path;

fn main() -> Result<()> {
    let compiler = std::env::args_os()
        .nth(1)
        .context("pass an absolute rustc.exe path")?;
    let compiler = Path::new(&compiler).canonicalize()?;
    let profile = crabfarm_compiler::msvc_linking::discover(&compiler)?;
    let hash = |path: &Path| -> Result<String> {
        Ok(blake3::hash(&std::fs::read(path)?).to_hex().to_string())
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "schema": 1,
            "target": crabfarm_compiler::msvc_linking::TARGET,
            "fingerprint": blake3::Hash::from_bytes(profile.fingerprint.0).to_hex().to_string(),
            "compiler": compiler,
            "compiler_blake3": hash(&compiler)?,
            "linker": profile.linker,
            "linker_blake3": hash(&profile.linker)?,
            "native_search_args": profile.args(),
        }))?
    );
    Ok(())
}
