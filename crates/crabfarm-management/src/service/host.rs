//! OS-backed startup registration and detached process launch.

use super::{CHILD_TIMEOUT, CmdResult, Host, Os, Target};
#[cfg(windows)]
use super::{RUN_SUBKEY, RUN_VALUE_NAME, UI_RUN_VALUE_NAME};
use anyhow::{Context, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Whether sign-in startup uses the selected data home. Windows inherits a
/// persistent per-user CRABFARM_HOME at sign-in; a process-only override still
/// represents an independent node and must not manage that startup entry.
/// Registry failures conservatively leave startup controls unavailable.
pub fn autostart_covers_data_dir(custom_home: Option<&std::ffi::OsStr>) -> bool {
    #[cfg(windows)]
    {
        let Ok(login_home) = crate::winreg::read_str("Environment", "CRABFARM_HOME") else {
            return false;
        };
        let login_home = login_home.map(|value| {
            if value.expand {
                crate::winreg::expand_env(&value.value)
            } else {
                value.value
            }
        });
        autostart_homes_match(custom_home, login_home.as_deref().map(std::ffi::OsStr::new))
    }
    #[cfg(not(windows))]
    custom_home.is_none_or(|h| h.is_empty())
}

#[cfg(windows)]
pub(super) fn autostart_homes_match(
    custom_home: Option<&std::ffi::OsStr>,
    login_home: Option<&std::ffi::OsStr>,
) -> bool {
    let Some(dirs) = directories::ProjectDirs::from("dev", "tanynguyen97", "crabfarm") else {
        return false;
    };
    let path = |home: Option<&std::ffi::OsStr>| {
        let path = home
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| dirs.data_dir().to_path_buf());
        if !path.is_absolute() {
            return None;
        }
        // Resolve existing aliases/junctions. Components also normalize trailing
        // separators for a home which has not been created yet.
        match path.canonicalize() {
            Ok(path) => Some(path),
            Err(_)
                if path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir) =>
            {
                None
            }
            Err(_) => Some(path.components().collect::<PathBuf>()),
        }
    };
    match (path(custom_home), path(login_home)) {
        (Some(selected), Some(login)) => {
            selected == login
                || selected
                    .to_str()
                    .zip(login.to_str())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        }
        _ => false,
    }
}

/// The `crabfarmd` next to this executable.
pub fn daemon_path(exe: &Path) -> anyhow::Result<PathBuf> {
    let name = if cfg!(windows) {
        "crabfarmd.exe"
    } else {
        "crabfarmd"
    };
    let p = exe
        .parent()
        .context("crabfarm has no parent directory")?
        .join(name);
    if !p.is_file() {
        bail!(
            "{} not found next to {}; reinstall crabfarm",
            name,
            exe.display()
        );
    }
    Ok(p)
}

pub fn current_target() -> anyhow::Result<Target> {
    let exe = std::env::current_exe().context("cannot find my own executable")?;
    let home = directories::BaseDirs::new()
        .context("no home directory")?
        .home_dir()
        .to_path_buf();
    #[cfg(unix)]
    // SAFETY: getuid has no failure mode and no arguments.
    let uid = unsafe { libc::getuid() };
    #[cfg(not(unix))]
    let uid = 0;
    let ui = exe
        .parent()
        .context("crabfarm has no parent directory")?
        .join(format!("crabfarm-ui{}", std::env::consts::EXE_SUFFIX));
    Ok(Target {
        os: Os::current(),
        home,
        uid,
        daemon: daemon_path(&exe)?,
        ui,
        data_dir: crate::config::data_dir()?,
    })
}

/// Start `crabfarmd` with no console and NO inherited handles. `std`'s
/// `Command` always passes `bInheritHandles = TRUE`, so any inheritable handle
/// of the caller (the output pipe of an installer or a CI step that waits for
/// end-of-output) would stay open inside the node for as long as it runs. Here
/// the child gets no handles at all (`bInheritHandles = FALSE`, no standard
/// handles; the node logs to a file) and a neutral working directory, so it
/// does not pin the caller's folder either.
#[cfg(windows)]
pub(super) fn spawn_detached_windows(daemon: &Path) -> anyhow::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
        DETACHED_PROCESS, PROCESS_INFORMATION, STARTUPINFOW,
    };
    let wide = |p: &std::ffi::OsStr| -> Vec<u16> { p.encode_wide().collect() };
    let exe = wide(daemon.as_os_str());
    anyhow::ensure!(
        !exe.contains(&0) && !exe.contains(&(b'"' as u16)),
        "unusable path for {}",
        daemon.display()
    );
    let app: Vec<u16> = exe.iter().copied().chain(std::iter::once(0)).collect();
    // The quoted path is the whole command line.
    let mut cmdline: Vec<u16> = std::iter::once(b'"' as u16)
        .chain(exe.iter().copied())
        .chain([b'"' as u16, 0])
        .collect();
    let cwd: Vec<u16> = wide(std::env::temp_dir().as_os_str())
        .into_iter()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: zeroed STARTUPINFOW/PROCESS_INFORMATION are the documented
    // initial state; every pointer passed is valid and NUL-terminated for the
    // duration of the call.
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            app.as_ptr(),
            cmdline.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0, // bInheritHandles = FALSE
            DETACHED_PROCESS
                | CREATE_NEW_PROCESS_GROUP
                | CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT,
            std::ptr::null(),
            cwd.as_ptr(),
            &si,
            &mut pi,
        );
        if ok == 0 {
            anyhow::bail!(
                "start {}: {}",
                daemon.display(),
                std::io::Error::last_os_error()
            );
        }
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    Ok(())
}

pub(crate) fn launch_detached(daemon: &Path) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        spawn_detached_windows(daemon)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;
        let mut cmd = std::process::Command::new(daemon);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.process_group(0);
        // The node is the user's process from here on; nothing is recorded.
        let _child = cmd
            .spawn()
            .with_context(|| format!("start {}", daemon.display()))?;
        Ok(())
    }
}

fn launch_detached_with_args(program: &Path, args: &[&str]) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use std::process::Stdio;
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::proctree::no_window(&mut command);
        command
            .spawn()
            .with_context(|| format!("start {}", program.display()))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        command
            .spawn()
            .with_context(|| format!("start {}", program.display()))?;
        Ok(())
    }
}

pub struct RealHost {
    data_dir: PathBuf,
}

impl RealHost {
    pub fn new(data_dir: PathBuf) -> RealHost {
        RealHost { data_dir }
    }
}

impl Host for RealHost {
    fn run_key_get(&self) -> anyhow::Result<Option<String>> {
        #[cfg(windows)]
        {
            Ok(crate::winreg::read_str(RUN_SUBKEY, RUN_VALUE_NAME)?.map(|v| v.value))
        }
        #[cfg(not(windows))]
        bail!("the Run key exists on Windows only")
    }

    fn run_key_set(&mut self, value: &str) -> anyhow::Result<()> {
        #[cfg(windows)]
        {
            crate::winreg::write_str(
                RUN_SUBKEY,
                RUN_VALUE_NAME,
                &crate::winreg::StrValue {
                    value: value.to_string(),
                    expand: false,
                },
            )
        }
        #[cfg(not(windows))]
        {
            let _ = value;
            bail!("the Run key exists on Windows only")
        }
    }

    fn run_key_delete(&mut self) -> anyhow::Result<bool> {
        #[cfg(windows)]
        {
            crate::winreg::delete_value(RUN_SUBKEY, RUN_VALUE_NAME)
        }
        #[cfg(not(windows))]
        bail!("the Run key exists on Windows only")
    }

    fn ui_run_key_get(&self) -> anyhow::Result<Option<String>> {
        #[cfg(windows)]
        {
            Ok(crate::winreg::read_str(RUN_SUBKEY, UI_RUN_VALUE_NAME)?.map(|v| v.value))
        }
        #[cfg(not(windows))]
        bail!("the Run key exists on Windows only")
    }

    fn ui_run_key_set(&mut self, value: &str) -> anyhow::Result<()> {
        #[cfg(windows)]
        {
            crate::winreg::write_str(
                RUN_SUBKEY,
                UI_RUN_VALUE_NAME,
                &crate::winreg::StrValue {
                    value: value.to_string(),
                    expand: false,
                },
            )
        }
        #[cfg(not(windows))]
        {
            let _ = value;
            bail!("the Run key exists on Windows only")
        }
    }

    fn ui_run_key_delete(&mut self) -> anyhow::Result<bool> {
        #[cfg(windows)]
        {
            crate::winreg::delete_value(RUN_SUBKEY, UI_RUN_VALUE_NAME)
        }
        #[cfg(not(windows))]
        bail!("the Run key exists on Windows only")
    }

    fn write_file(&mut self, path: &Path, content: &str) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
        std::fs::write(path, content).with_context(|| format!("write {}", path.display()))
    }

    fn remove_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e).with_context(|| format!("remove {}", path.display())),
        }
    }

    fn read_file(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn run(&mut self, program: &str, args: &[String]) -> anyhow::Result<CmdResult> {
        use std::process::Stdio;
        let mut cmd = std::process::Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::proctree::no_window(&mut cmd);
        let mut child = cmd.spawn().with_context(|| format!("start {program}"))?;
        let deadline = std::time::Instant::now() + CHILD_TIMEOUT;
        loop {
            if let Some(st) = child.try_wait()? {
                return Ok(CmdResult { ok: st.success() });
            }
            if std::time::Instant::now() >= deadline {
                // Our own child only.
                let _ = child.kill();
                let _ = child.wait();
                bail!(
                    "{program} did not finish within {} s",
                    CHILD_TIMEOUT.as_secs()
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn start_detached(&mut self, daemon: &Path) -> anyhow::Result<()> {
        launch_detached(daemon)
    }

    fn start_ui_detached(&mut self, ui: &Path) -> anyhow::Result<()> {
        launch_detached_with_args(ui, &["--tray"])
    }

    fn node_running(&self) -> bool {
        crate::daemon::node_running(&self.data_dir)
    }
}
