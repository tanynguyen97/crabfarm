//! Local npm checks for explicitly trusted repositories. No package installation.
use super::*;
use std::io::Read;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Script {
    Check,
    Test,
}

impl Script {
    fn failed(self) -> ProbeIssue {
        match self {
            Self::Check => ProbeIssue::NpmCheckFailed,
            Self::Test => ProbeIssue::NpmTestFailed,
        }
    }
}

fn script(path: &Path) -> Result<Script, ProbeIssue> {
    const MAX_MANIFEST: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path.join("package.json"))
        .and_then(|file| file.take(MAX_MANIFEST + 1).read_to_end(&mut bytes))
        .map_err(|_| ProbeIssue::NpmManifest)?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(ProbeIssue::NpmManifest);
    }
    let manifest: serde_json::Value = serde_json::from_slice(&bytes)
        .ok()
        .filter(serde_json::Value::is_object)
        .ok_or(ProbeIssue::NpmManifest)?;
    for (name, script) in [("check", Script::Check), ("test", Script::Test)] {
        if manifest["scripts"][name]
            .as_str()
            .is_some_and(|value| !value.trim().is_empty())
        {
            return Ok(script);
        }
    }
    Err(ProbeIssue::NpmScript)
}

fn command(path: &Path, scratch: &Path, script: Script) -> Command {
    let mut command = Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" });
    command
        .current_dir(path)
        .args([
            "--offline",
            "--ignore-scripts",
            "--no-update-notifier",
            "run",
            match script {
                Script::Check => "check",
                Script::Test => "test",
            },
        ])
        .env("npm_config_cache", scratch.join("npm-cache"))
        .env("TMPDIR", scratch)
        .env("TEMP", scratch)
        .env("TMP", scratch);
    command
}

pub(super) fn test(home: &Path, path: &Path) -> anyhow::Result<&'static str> {
    let script = script(path)?;
    let root = home
        .join("repository-tests")
        .join(format!("{:032x}", rand::random::<u128>()));
    std::fs::create_dir_all(&root).map_err(|_| ProbeIssue::NpmCleanup)?;
    let result = crabfarm_platform::capture::run(
        &mut command(path, &root, script),
        Duration::from_secs(120),
        1024 * 1024,
    );
    std::fs::remove_dir_all(root).map_err(|_| ProbeIssue::NpmCleanup)?;
    let output = result.map_err(|error| {
        if error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            ProbeIssue::NpmUnavailable
        } else {
            script.failed()
        }
    })?;
    anyhow::ensure!(output.status.success(), script.failed());
    Ok(match script {
        Script::Check => "npm run check passed locally. No remote test ran.",
        Script::Test => "npm test passed locally. No remote test ran.",
    })
}

#[cfg(test)]
mod tests;
