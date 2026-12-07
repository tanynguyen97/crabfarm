//! Toolchain identity, lookup and installation (DESIGN section 7).

use crate::proto::ToolchainId;
use anyhow::{Context, bail};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod auto;
mod process;
mod scan;
mod validation;

use auto::{AUTO_FILE, load_auto, newly_added, write_auto};
use process::{kill_pid, run_capture, wait_with_timeout};
use scan::{rustup_command, scan_installed};
pub use validation::{
    valid_commit_date, valid_commit_hash, valid_release, valid_target, validate_request,
};

/// Timeout of the cheap queries (`rustc -vV`, `rustup toolchain list`, ...).
const QUERY_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout of one rustup install child.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Timeout of one `rustup toolchain uninstall` child.
const UNINSTALL_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Default of the `max_auto_toolchains` config value.
pub use crate::config::DEFAULT_MAX_AUTO_TOOLCHAINS;
/// Remembered failed (spec, target) pairs; the least recently used is dropped.
const FAILED_CAP: usize = 64;

/// Parse `rustc -vV` output.
pub fn parse_version_verbose(out: &str) -> anyhow::Result<ToolchainId> {
    let (mut release, mut hash, mut date, mut host) = (None, None, None, None);
    for line in out.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim().to_string();
        match k.trim() {
            "release" => release = Some(v),
            "commit-hash" => hash = Some(v),
            "commit-date" => date = Some(v),
            "host" => host = Some(v),
            _ => {}
        }
    }
    let release = release.context("rustc -vV: no `release` line")?;
    let commit_hash = hash.context("rustc -vV: no `commit-hash` line")?;
    let host = host.context("rustc -vV: no `host` line")?;
    // Builds from source tarballs report `unknown`; such a toolchain can never
    // be proven equal to another one, so it is rejected instead of matched.
    if commit_hash.is_empty() || commit_hash == "unknown" {
        bail!("rustc -vV: toolchain has no commit hash");
    }
    Ok(ToolchainId {
        release,
        commit_hash,
        commit_date: date.unwrap_or_default(),
        host,
    })
}

/// Run `<rustc> -vV` (timeout 30 s) and parse it.
pub fn query(rustc: &Path) -> anyhow::Result<ToolchainId> {
    let mut cmd = Command::new(rustc);
    cmd.arg("-vV");
    let out =
        run_capture(cmd, QUERY_TIMEOUT).with_context(|| format!("run {} -vV", rustc.display()))?;
    parse_version_verbose(&out)
}

/// An installed toolchain on this machine.
#[derive(Clone, Debug)]
pub struct Installed {
    pub id: ToolchainId,
    /// rustup toolchain name, e.g. `1.100.0-x86_64-pc-windows-msvc`.
    pub name: String,
    /// Direct path to `bin/rustc(.exe)` (not the rustup proxy).
    pub rustc: PathBuf,
    /// Installed targets (`rustup target list --installed --toolchain <name>`).
    pub targets: Vec<String>,
}

/// A target belongs to the same compiler entry, never another installation.
pub fn supports_target(
    compiler: &ToolchainId,
    targets: &[String],
    requested: &ToolchainId,
    target: &str,
) -> bool {
    compiler.same_compiler(requested) && targets.iter().any(|entry| entry == target)
}

pub fn advertised_target(
    status: &crate::proto::Status,
    requested: &ToolchainId,
    target: &str,
) -> bool {
    status
        .toolchains
        .iter()
        .zip(&status.targets)
        .any(|(compiler, targets)| supports_target(compiler, targets, requested, target))
}

#[derive(Default)]
struct State {
    stopping: bool,
    installed: Vec<Installed>,
    /// The single background install, with the PID of its current rustup child.
    installing: Option<InstallState>,
    /// (spec, target) pairs whose install failed in this process; not retried,
    /// so an unavailable toolchain does not trigger a download loop.
    failed: FailedSet,
    /// rustup names of the toolchains this node installed on its own (a peer
    /// asked for them); persisted in `AUTO_FILE`, counted against the cap.
    auto: Vec<String>,
}

/// Bounded LRU set: peers choose the specs, so the set must not grow with them.
#[derive(Default)]
struct FailedSet {
    order: VecDeque<(String, String)>,
}

impl FailedSet {
    /// True when `key` is present; a hit counts as a use.
    fn contains(&mut self, key: &(String, String)) -> bool {
        match self.order.iter().position(|k| k == key) {
            Some(i) => {
                if let Some(k) = self.order.remove(i) {
                    self.order.push_back(k);
                }
                true
            }
            None => false,
        }
    }

    fn insert(&mut self, key: (String, String)) {
        if let Some(i) = self.order.iter().position(|k| *k == key) {
            self.order.remove(i);
        }
        self.order.push_back(key);
        while self.order.len() > FAILED_CAP {
            self.order.pop_front();
        }
    }
}

struct InstallState {
    pid: Option<u32>,
}

/// Built-in target names by compiler build (release, commit hash).
type TargetLists = HashMap<(String, String), Arc<HashSet<String>>>;

struct Inner {
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
    data_dir: PathBuf,
    auto_install: bool,
    /// Most toolchains this node installs on its own (`max_auto_toolchains`).
    max_auto: usize,
    state: Mutex<State>,
    /// `rustc --print target-list` per compiler build (release, commit hash),
    /// asked once (CF-28 R2).
    target_lists: Mutex<TargetLists>,
}

/// Executing-peer toolchain registry. Thread-safe; installs run in the
/// background with a 30-minute timeout, child PIDs recorded and only those
/// killed on timeout or shutdown.
#[derive(Clone)]
pub struct Toolchains {
    inner: Arc<Inner>,
}

impl Toolchains {
    /// Scan `rustup toolchain list` (+ `rustc -vV` per toolchain, cached on
    /// disk in `<data>/toolchains.toml` by toolchain dir mtime).
    pub fn scan(data_dir: &Path, auto_install: bool) -> anyhow::Result<Toolchains> {
        Self::scan_with(data_dir, auto_install, DEFAULT_MAX_AUTO_TOOLCHAINS)
    }

    /// Like [`Toolchains::scan`] with an explicit `max_auto_toolchains`.
    pub fn scan_with(
        data_dir: &Path,
        auto_install: bool,
        max_auto: usize,
    ) -> anyhow::Result<Toolchains> {
        let installed = scan_installed(data_dir)?;
        Ok(Self::with_installed_cap(
            data_dir,
            auto_install,
            max_auto,
            installed,
        ))
    }

    /// Registry over a known list (no rustup access); used by tests.
    pub fn with_installed(
        data_dir: &Path,
        auto_install: bool,
        installed: Vec<Installed>,
    ) -> Toolchains {
        Self::with_installed_cap(
            data_dir,
            auto_install,
            DEFAULT_MAX_AUTO_TOOLCHAINS,
            installed,
        )
    }

    /// [`Toolchains::with_installed`] with an explicit cap.
    pub fn with_installed_cap(
        data_dir: &Path,
        auto_install: bool,
        max_auto: usize,
        installed: Vec<Installed>,
    ) -> Toolchains {
        let auto = load_auto(data_dir, &installed);
        Toolchains {
            inner: Arc::new(Inner {
                workers: Mutex::new(Vec::new()),
                data_dir: data_dir.to_path_buf(),
                auto_install,
                max_auto,
                state: Mutex::new(State {
                    installed,
                    auto,
                    ..State::default()
                }),
                target_lists: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Re-read the machine's toolchains (after an install).
    pub fn rescan(&self) -> anyhow::Result<()> {
        let installed = scan_installed(&self.inner.data_dir)?;
        let mut st = self.lock();
        // A toolchain the user removed by hand no longer counts against the cap.
        st.auto.retain(|n| installed.iter().any(|t| t.name == *n));
        st.installed = installed;
        Ok(())
    }

    /// Toolchains this node installed on its own (tests and diagnostics).
    pub fn auto_installed(&self) -> Vec<String> {
        self.lock().auto.clone()
    }

    fn save_auto(&self, names: &[String]) {
        if let Err(e) = write_auto(&self.inner.data_dir, names) {
            tracing::warn!("could not persist {AUTO_FILE}: {e:#}");
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // A panic while holding the lock leaves plain data behind; keep going.
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether `target` is one of the targets `rustc` ships with: it appears
    /// in `rustc --print target-list` of the installed toolchain `id` (a JSON
    /// specification or any custom name does not). False when the toolchain is
    /// not installed here or the list cannot be read: the compile cache then
    /// stays out of it (CF-28 R2). Runs rustc once per toolchain, so call it
    /// off the async threads.
    pub fn is_builtin_target(&self, id: &ToolchainId, target: &str) -> bool {
        let key = (id.release.clone(), id.commit_hash.clone());
        let cached = self
            .inner
            .target_lists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned();
        let list = match cached {
            Some(l) => l,
            None => {
                let Some(rustc) = self
                    .lock()
                    .installed
                    .iter()
                    .find(|t| t.id.same_compiler(id))
                    .map(|t| t.rustc.clone())
                else {
                    return false;
                };
                let mut cmd = Command::new(rustc);
                cmd.args(["--print", "target-list"]);
                let Ok(out) = run_capture(cmd, QUERY_TIMEOUT) else {
                    return false;
                };
                let l: Arc<HashSet<String>> = Arc::new(
                    out.lines()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect(),
                );
                if l.is_empty() {
                    return false;
                }
                self.inner
                    .target_lists
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, l.clone());
                l
            }
        };
        list.contains(target)
    }

    /// Installed toolchains for `Status`.
    pub fn list(&self) -> Vec<Installed> {
        self.lock().installed.clone()
    }

    /// True while a background install is running.
    pub fn is_installing(&self) -> bool {
        self.lock().installing.is_some()
    }

    /// Kill the rustup child of a running install, if any (node shutdown).
    /// Only the recorded PID is touched.
    pub fn shutdown(&self) {
        let mut state = self.lock();
        state.stopping = true;
        let pid = state.installing.as_ref().and_then(|i| i.pid);
        if let Some(pid) = pid {
            kill_pid(pid);
        }
        let workers =
            std::mem::take(&mut *self.inner.workers.lock().unwrap_or_else(|e| e.into_inner()));
        drop(state);
        for worker in workers {
            let _ = worker.join();
        }
    }

    /// Inspect installed toolchains without requesting installation.
    pub fn installed_for(&self, id: &ToolchainId, target: &str) -> Option<Installed> {
        self.lock()
            .installed
            .iter()
            .find(|installed| supports_target(&installed.id, &installed.targets, id, target))
            .cloned()
    }

    /// Resolve a toolchain that can build `target` for `id` right now.
    /// When missing and auto_install is on, start installing (toolchain
    /// and/or target) in the background and return `None`.
    pub fn resolve(&self, id: &ToolchainId, target: &str) -> Option<Installed> {
        let spec = Self::install_spec(id);
        let mut st = self.lock();
        let matching = || st.installed.iter().filter(|t| t.id.same_compiler(id));
        if let Some(t) = st
            .installed
            .iter()
            .find(|t| supports_target(&t.id, &t.targets, id, target))
        {
            return Some(t.clone());
        }
        let already_installed = matching().next().is_some();
        if st.stopping || !self.inner.auto_install || st.installing.is_some() {
            return None;
        }
        // The id comes from a peer and ends up as rustup arguments and a
        // download: nothing unvalidated reaches that far.
        if let Err(e) = validate_request(id, target) {
            tracing::warn!("toolchain request refused: {e}");
            return None;
        }
        let key = (spec.clone(), target.to_string());
        if st.failed.contains(&key) {
            return None;
        }
        if !already_installed && st.auto.len() >= self.inner.max_auto {
            tracing::warn!(
                "toolchain {spec} not installed: {} auto-installed toolchains reach max_auto_toolchains",
                st.auto.len()
            );
            return None;
        }
        st.installing = Some(InstallState { pid: None });

        let this = self.clone();
        let id = id.clone();
        let target = target.to_string();
        let spawned = std::thread::Builder::new()
            .name("crabfarm-install".into())
            .spawn(move || {
                let ok = match this.install_blocking(&id, &spec, &target) {
                    Ok(()) => true,
                    Err(e) => {
                        tracing::warn!("toolchain install {spec} (target {target}) failed: {e:#}");
                        false
                    }
                };
                let mut st = this.lock();
                st.installing = None;
                if !ok {
                    st.failed.insert((spec, target));
                }
            });
        match spawned {
            Ok(worker) => {
                let mut workers = self.inner.workers.lock().unwrap_or_else(|e| e.into_inner());
                // Reap completed workers rather than retaining one per install.
                let mut index = 0;
                while index < workers.len() {
                    if workers[index].is_finished() {
                        let _ = workers.swap_remove(index).join();
                    } else {
                        index += 1;
                    }
                }
                workers.push(worker);
            }
            Err(_) => st.installing = None,
        }
        None
    }

    /// Install steps, run on the background thread.
    fn install_blocking(&self, id: &ToolchainId, spec: &str, target: &str) -> anyhow::Result<()> {
        let matching = || self.list().into_iter().filter(|t| t.id.same_compiler(id));
        if matching().any(|t| t.targets.iter().any(|x| x == target)) {
            return Ok(());
        }
        let mut found = matching().next();
        if found.is_none() {
            tracing::info!("installing toolchain {spec}");
            let before: Vec<String> = self.list().into_iter().map(|t| t.name).collect();
            let mut cmd = rustup_command();
            cmd.args([
                "toolchain",
                "install",
                spec,
                "--profile",
                "minimal",
                "--no-self-update",
            ]);
            let install_res = self.run_recorded(cmd, INSTALL_TIMEOUT);
            // Even a failed or timed out install may have left a toolchain.
            let rescan_res = self.rescan();
            let added = newly_added(&before, &self.list());
            if !added.is_empty() {
                let mut st = self.lock();
                for n in &added {
                    if !st.auto.contains(n) {
                        st.auto.push(n.clone());
                    }
                }
                let names = st.auto.clone();
                drop(st);
                self.save_auto(&names);
            }
            install_res?;
            rescan_res?;
            found = self.list().into_iter().find(|t| t.id.same_compiler(id));
            if found.is_none() {
                // The spec resolved to a different build (for example a newer
                // nightly): never use it for this job, and do not keep it.
                self.uninstall_auto(&added);
                bail!(
                    "toolchain {spec} installed but commit {} was not found; not used",
                    short(&id.commit_hash)
                );
            }
        }
        let Some(t) = found else {
            bail!("toolchain vanished")
        };
        if !t.targets.iter().any(|x| x == target) {
            tracing::info!("adding target {target} to {}", t.name);
            let mut cmd = rustup_command();
            cmd.args(["target", "add", "--toolchain", &t.name, target]);
            self.run_recorded(cmd, INSTALL_TIMEOUT)?;
            self.rescan()?;
            let ok = self
                .list()
                .iter()
                .any(|t| supports_target(&t.id, &t.targets, id, target));
            if !ok {
                bail!("target {target} still missing after rustup target add");
            }
        }
        Ok(())
    }

    /// Run one rustup child with the install timeout, recording its PID so
    /// that only this process can be killed.
    fn run_recorded(&self, mut cmd: Command, timeout: Duration) -> anyhow::Result<()> {
        crate::proctree::no_window(&mut cmd);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut state = self.lock();
        anyhow::ensure!(!state.stopping, "toolchain registry is shutting down");
        let mut child = cmd.spawn().context("spawn rustup")?;
        if let Some(i) = state.installing.as_mut() {
            i.pid = Some(child.id());
        }
        drop(state);
        let res = wait_with_timeout(&mut child, timeout);
        if let Some(i) = self.lock().installing.as_mut() {
            i.pid = None;
        }
        let status = res?;
        if !status.success() {
            bail!("rustup exited with {status}");
        }
        Ok(())
    }

    /// Remove toolchains this node itself just installed (`names` come from
    /// [`newly_added`]); never touches anything else. Failures are logged.
    fn uninstall_auto(&self, names: &[String]) {
        for name in names {
            let mut cmd = rustup_command();
            cmd.args(["toolchain", "uninstall", name]);
            if let Err(e) = self.run_recorded(cmd, UNINSTALL_TIMEOUT) {
                tracing::warn!("could not uninstall {name}: {e:#}");
            }
        }
        if let Err(e) = self.rescan() {
            tracing::warn!("rescan after uninstall failed: {e:#}");
        }
        let names = self.lock().auto.clone();
        self.save_auto(&names);
    }

    /// rustup spec for an id: `release` for stable/beta, `nightly-<commit
    /// date + 1 day>` for nightly; install is verified by commit hash.
    pub fn install_spec(id: &ToolchainId) -> String {
        if id.release.contains("-nightly") {
            if let Some(d) = next_day(&id.commit_date) {
                return format!("nightly-{d}");
            }
            return "nightly".to_string();
        }
        id.release.clone()
    }
}

fn short(hash: &str) -> &str {
    &hash[..hash.len().min(10)]
}

/// `YYYY-MM-DD` plus one day, `None` when the input is not such a date.
fn next_day(date: &str) -> Option<String> {
    let mut it = date.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    if it.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days-from-civil / civil-from-days (proleptic Gregorian).
    let (yy, mm) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * mm + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468 + 1;

    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let nd = doy - (153 * mp + 2) / 5 + 1;
    let nm = if mp < 10 { mp + 3 } else { mp - 9 };
    let ny = yoe + era * 400 + i64::from(nm <= 2);
    Some(format!("{ny:04}-{nm:02}-{nd:02}"))
}

#[cfg(test)]
mod tests;
