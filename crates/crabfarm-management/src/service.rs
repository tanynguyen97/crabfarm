//! `crabfarm service install|uninstall|status`: explicit opt-in autostart of
//! the node (`crabfarmd`) for the current user, never with admin rights.
//!
//! - Windows: HKCU `...\Run` value `crabfarm`.
//! - macOS: a LaunchAgent plist, loaded with `launchctl bootstrap gui/<uid>`.
//! - Linux: a systemd user unit, `systemctl --user enable --now`.
//!
//! The logic runs against the [`Host`] trait; tests use an in-memory fake for
//! all three systems, [`RealHost`] is the only code that touches the machine.

use anyhow::{Context, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const RUN_VALUE_NAME: &str = "crabfarm";
pub const UI_RUN_VALUE_NAME: &str = "crabfarm-ui";
pub const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const LAUNCHD_LABEL: &str = "dev.tanynguyen97.crabfarm";
pub const SYSTEMD_UNIT: &str = "crabfarm.service";
/// Every child process (launchctl, systemctl) gets this long.
pub const CHILD_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// Everything the file names and commands depend on.
#[derive(Clone, Debug)]
pub struct Target {
    pub os: Os,
    pub home: PathBuf,
    pub uid: u32,
    /// Absolute path of `crabfarmd`.
    pub daemon: PathBuf,
    /// Absolute path of the companion desktop UI.
    pub ui: PathBuf,
    pub data_dir: PathBuf,
}

impl Target {
    pub fn plist_path(&self) -> PathBuf {
        self.home
            .join("Library/LaunchAgents")
            .join(format!("{LAUNCHD_LABEL}.plist"))
    }

    pub fn unit_path(&self) -> PathBuf {
        self.home.join(".config/systemd/user").join(SYSTEMD_UNIT)
    }
}

/// The Run value: the quoted path, so a space in the profile path is safe.
pub fn run_value(daemon: &Path) -> String {
    format!("\"{}\"", daemon.display())
}

pub fn ui_run_value(ui: &Path) -> String {
    format!("\"{}\" --tray", ui.display())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// LaunchAgent: start at login, restart only after a crash (a clean exit,
/// including "another node is already running", stays down).
pub fn plist(daemon: &Path, data_dir: &Path) -> String {
    let log = data_dir.join("logs").join("launchd.log");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCHD_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{daemon}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>10</integer>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
        daemon = xml_escape(&daemon.display().to_string()),
        log = xml_escape(&log.display().to_string()),
    )
}

/// systemd user unit. `%` is special in unit files and doubled.
pub fn systemd_unit(daemon: &Path) -> String {
    let exe = daemon
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!(
        "[Unit]\n\
         Description=crabfarm node (distributed rustc farm)\n\
         \n\
         [Service]\n\
         ExecStart=\"{exe}\"\n\
         Restart=on-failure\n\
         RestartSec=10\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

pub struct CmdResult {
    pub ok: bool,
}

/// The machine, as far as the service commands touch it.
pub trait Host {
    fn run_key_get(&self) -> anyhow::Result<Option<String>>;
    fn run_key_set(&mut self, value: &str) -> anyhow::Result<()>;
    fn run_key_delete(&mut self) -> anyhow::Result<bool>;
    fn ui_run_key_get(&self) -> anyhow::Result<Option<String>>;
    fn ui_run_key_set(&mut self, value: &str) -> anyhow::Result<()>;
    fn ui_run_key_delete(&mut self) -> anyhow::Result<bool>;
    fn write_file(&mut self, path: &Path, content: &str) -> anyhow::Result<()>;
    fn remove_file(&mut self, path: &Path) -> anyhow::Result<bool>;
    fn read_file(&self, path: &Path) -> Option<String>;
    /// Run a program with a timeout; stdio is discarded.
    fn run(&mut self, program: &str, args: &[String]) -> anyhow::Result<CmdResult>;
    /// Start `crabfarmd` as the user's own detached process.
    fn start_detached(&mut self, daemon: &Path) -> anyhow::Result<()>;
    fn start_ui_detached(&mut self, ui: &Path) -> anyhow::Result<()>;
    fn node_running(&self) -> bool;
}

fn s(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// Turn autostart on. Returns lines for the user.
pub fn install(host: &mut dyn Host, t: &Target) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    match t.os {
        Os::Windows => {
            let ui_already_registered = host
                .ui_run_key_get()?
                .is_some_and(|value| value == ui_run_value(&t.ui));
            host.run_key_set(&run_value(&t.daemon))?;
            host.ui_run_key_set(&ui_run_value(&t.ui))?;
            out.push("Autostart on: crabfarmd and the Crabfarm UI start when you sign in.".into());
            // The Run key only acts at the next sign-in.
            if host.node_running() {
                out.push("The node is already running.".into());
            } else {
                host.start_detached(&t.daemon)?;
                out.push("Started the node now.".into());
            }
            if !ui_already_registered {
                host.start_ui_detached(&t.ui)?;
                out.push("Started the UI in the tray now.".into());
            }
        }
        Os::MacOs => {
            let plist_path = t.plist_path();
            host.write_file(&plist_path, &plist(&t.daemon, &t.data_dir))?;
            let domain = format!("gui/{}", t.uid);
            // Re-installing: unload an older copy first; "not loaded" is fine.
            let _ = host.run(
                "launchctl",
                &s(&["bootout", &format!("{domain}/{LAUNCHD_LABEL}")]),
            );
            let r = host.run(
                "launchctl",
                &s(&["bootstrap", &domain, &plist_path.display().to_string()]),
            )?;
            if !r.ok {
                bail!(
                    "`launchctl bootstrap {domain}` failed; the plist is at {}",
                    plist_path.display()
                );
            }
            out.push("Autostart on: a LaunchAgent starts the node at login (and now).".into());
        }
        Os::Linux => {
            host.write_file(&t.unit_path(), &systemd_unit(&t.daemon))?;
            let r = host.run("systemctl", &s(&["--user", "daemon-reload"]))?;
            if !r.ok {
                bail!(
                    "`systemctl --user daemon-reload` failed (is a systemd user session running?)"
                );
            }
            let r = host.run(
                "systemctl",
                &s(&["--user", "enable", "--now", SYSTEMD_UNIT]),
            )?;
            if !r.ok {
                bail!("`systemctl --user enable --now {SYSTEMD_UNIT}` failed");
            }
            out.push(
                "Autostart on: the systemd user service starts the node at login (and now).".into(),
            );
            out.push(
                "To keep it running when you are logged out: `loginctl enable-linger $USER`."
                    .into(),
            );
        }
    }
    Ok(out)
}

/// Remove this installation's startup registration. Unix service managers
/// also unload/stop their managed instance; Windows only removes registration.
pub fn uninstall(host: &mut dyn Host, t: &Target) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    match t.os {
        Os::Windows => match host.run_key_get()? {
            None => out.push("Autostart was not on.".to_string()),
            // Another install's entry is not ours to remove (CF-27).
            Some(v) if v != run_value(&t.daemon) => out.push(
                "Autostart points at another crabfarm install; it was left alone. \
                 Run `crabfarm service uninstall` from that install to turn it off."
                    .to_string(),
            ),
            Some(_) => {
                host.run_key_delete()?;
                host.ui_run_key_delete()?;
                out.push("Autostart off.".to_string());
            }
        },
        Os::MacOs => {
            let _ = host.run(
                "launchctl",
                &s(&["bootout", &format!("gui/{}/{LAUNCHD_LABEL}", t.uid)]),
            );
            let was = host.remove_file(&t.plist_path())?;
            out.push(if was {
                "Autostart off.".to_string()
            } else {
                "Autostart was not on.".to_string()
            });
        }
        Os::Linux => {
            let _ = host.run(
                "systemctl",
                &s(&["--user", "disable", "--now", SYSTEMD_UNIT]),
            );
            let was = host.remove_file(&t.unit_path())?;
            let _ = host.run("systemctl", &s(&["--user", "daemon-reload"]));
            out.push(if was {
                "Autostart off.".to_string()
            } else {
                "Autostart was not on.".to_string()
            });
        }
    }
    Ok(out)
}

/// Explicitly configure per-user startup from the UI after confirmation.
/// The caller must first check that the selected data home matches sign-in.
pub fn set_autostart(host: &mut dyn Host, t: &Target, enabled: bool) -> anyhow::Result<()> {
    if enabled {
        install(host, t)?;
    } else if t.os == Os::Windows {
        // The confirmed UI control manages sign-in startup for this data home,
        // including an entry installed by a different Crabfarm executable.
        // CLI/uninstaller cleanup retains uninstall's install-ownership guard.
        host.run_key_delete()?;
        host.ui_run_key_delete()?;
    } else {
        uninstall(host, t)?;
    }
    anyhow::ensure!(
        status(host, t)?.autostart == enabled,
        "startup configuration did not change"
    );
    Ok(())
}

pub struct Status {
    pub autostart: bool,
    /// The entry exists but points at a different crabfarmd than this one.
    pub stale: bool,
    pub node_running: bool,
}

pub fn status(host: &dyn Host, t: &Target) -> anyhow::Result<Status> {
    let (autostart, stale) = match t.os {
        Os::Windows => match (host.run_key_get()?, host.ui_run_key_get()?) {
            // The node entry is what starts the node at sign-in. An install
            // from before the tray existed, or one whose UI entry was never
            // written, is still on; a wrong path for either entry is stale.
            (Some(v), ui) => (
                true,
                v != run_value(&t.daemon) || ui.is_some_and(|ui| ui != ui_run_value(&t.ui)),
            ),
            // Only a tray entry: the node does not start, but a leftover is
            // still worth reporting to the repair path.
            (None, Some(ui)) => (false, ui != ui_run_value(&t.ui)),
            (None, None) => (false, false),
        },
        Os::MacOs => match host.read_file(&t.plist_path()) {
            Some(c) => (true, c != plist(&t.daemon, &t.data_dir)),
            None => (false, false),
        },
        Os::Linux => match host.read_file(&t.unit_path()) {
            Some(c) => (true, c != systemd_unit(&t.daemon)),
            None => (false, false),
        },
    };
    Ok(Status {
        autostart,
        stale,
        node_running: host.node_running(),
    })
}

/// After `farm create` / `farm join`: a node that autostart launched before the
/// machine was in a farm has already exited. launchd and systemd restart it on
/// their own (a failed start counts as a crash); the Windows Run key does not,
/// so start it here. Returns a line for the user when it did.
pub fn start_after_setup(host: &mut dyn Host, t: &Target) -> anyhow::Result<Option<String>> {
    if t.os != Os::Windows {
        return Ok(None);
    }
    // Only for the install the Run key points at: a crabfarm that merely
    // runs from somewhere else (a build tree, the tests) starts nothing.
    let ours = host
        .run_key_get()?
        .is_some_and(|v| v == run_value(&t.daemon));
    if !ours || host.node_running() {
        return Ok(None);
    }
    host.start_detached(&t.daemon)?;
    Ok(Some("Started the node (autostart is on).".into()))
}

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
fn autostart_homes_match(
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
fn spawn_detached_windows(daemon: &Path) -> anyhow::Result<()> {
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

#[cfg(test)]
mod tests;
