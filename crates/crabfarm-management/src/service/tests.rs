#[cfg(windows)]
use super::host::{autostart_homes_match, spawn_detached_windows};
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Fake {
    run_key: Option<String>,
    ui_run_key: Option<String>,
    files: BTreeMap<PathBuf, String>,
    commands: Vec<String>,
    started: Vec<PathBuf>,
    running: bool,
    fail_command: Option<&'static str>,
    retain_run_key: bool,
}

impl Host for Fake {
    fn run_key_get(&self) -> anyhow::Result<Option<String>> {
        Ok(self.run_key.clone())
    }
    fn run_key_set(&mut self, v: &str) -> anyhow::Result<()> {
        self.run_key = Some(v.into());
        Ok(())
    }
    fn run_key_delete(&mut self) -> anyhow::Result<bool> {
        if self.retain_run_key {
            return Ok(false);
        }
        Ok(self.run_key.take().is_some())
    }
    fn ui_run_key_get(&self) -> anyhow::Result<Option<String>> {
        Ok(self.ui_run_key.clone())
    }
    fn ui_run_key_set(&mut self, v: &str) -> anyhow::Result<()> {
        self.ui_run_key = Some(v.into());
        Ok(())
    }
    fn ui_run_key_delete(&mut self) -> anyhow::Result<bool> {
        Ok(self.ui_run_key.take().is_some())
    }
    fn write_file(&mut self, p: &Path, c: &str) -> anyhow::Result<()> {
        self.files.insert(p.into(), c.into());
        Ok(())
    }
    fn remove_file(&mut self, p: &Path) -> anyhow::Result<bool> {
        Ok(self.files.remove(p).is_some())
    }
    fn read_file(&self, p: &Path) -> Option<String> {
        self.files.get(p).cloned()
    }
    fn run(&mut self, program: &str, args: &[String]) -> anyhow::Result<CmdResult> {
        let line = format!("{program} {}", args.join(" "));
        let ok = !self.fail_command.is_some_and(|f| line.contains(f));
        self.commands.push(line);
        Ok(CmdResult { ok })
    }
    fn start_detached(&mut self, d: &Path) -> anyhow::Result<()> {
        self.started.push(d.into());
        self.running = true;
        Ok(())
    }
    fn start_ui_detached(&mut self, d: &Path) -> anyhow::Result<()> {
        self.started.push(d.into());
        Ok(())
    }
    fn node_running(&self) -> bool {
        self.running
    }
}

fn target(os: Os) -> Target {
    Target {
        os,
        home: PathBuf::from("/home/u"),
        uid: 501,
        daemon: PathBuf::from("/opt/cf/crabfarmd"),
        ui: PathBuf::from("/opt/cf/crabfarm-ui"),
        data_dir: PathBuf::from("/data/crabfarm"),
    }
}

#[test]
fn windows_run_value_is_the_quoted_daemon_path() {
    let mut t = target(Os::Windows);
    t.daemon = PathBuf::from(r"C:\Users\A B\AppData\Local\Programs\crabfarm\crabfarmd.exe");
    let mut h = Fake::default();
    install(&mut h, &t).unwrap();
    assert_eq!(
        h.run_key.as_deref(),
        Some(r#""C:\Users\A B\AppData\Local\Programs\crabfarm\crabfarmd.exe""#)
    );
}

#[test]
fn windows_uninstall_removes_an_owned_tray_entry_even_if_the_node_entry_is_gone() {
    let t = target(Os::Windows);
    let mut h = Fake {
        run_key: Some(run_value(&t.daemon)),
        ui_run_key: Some(ui_run_value(&t.ui)),
        ..Default::default()
    };
    uninstall(&mut h, &t).unwrap();
    assert!(h.ui_run_key.is_none());
}

#[test]
fn windows_install_starts_the_node_once_and_uninstall_removes_the_key() {
    let t = target(Os::Windows);
    let mut h = Fake::default();
    install(&mut h, &t).unwrap();
    assert_eq!(h.started, vec![t.daemon.clone(), t.ui.clone()]);
    // A second install does not start a second node.
    install(&mut h, &t).unwrap();
    assert_eq!(h.started.len(), 2);
    assert!(status(&h, &t).unwrap().autostart);
    uninstall(&mut h, &t).unwrap();
    assert!(h.run_key.is_none());
    assert!(!status(&h, &t).unwrap().autostart);
    // Nothing to remove the second time is not an error.
    uninstall(&mut h, &t).unwrap();
}

/// CF-27: `service uninstall` removes only the Run value that points at
/// THIS install, and says so when it is another one.
#[test]
fn windows_uninstall_leaves_another_installs_entry_alone() {
    let t = target(Os::Windows);
    let mut other = target(Os::Windows);
    other.daemon = PathBuf::from(r"D:\elsewhere\crabfarmd.exe");
    let mut h = Fake {
        run_key: Some(run_value(&other.daemon)),
        ..Default::default()
    };
    let lines = uninstall(&mut h, &t).unwrap();
    assert_eq!(h.run_key, Some(run_value(&other.daemon)));
    assert!(lines[0].contains("another crabfarm install"), "{lines:?}");
    // Its own entry still goes.
    h.run_key = Some(run_value(&t.daemon));
    assert_eq!(uninstall(&mut h, &t).unwrap(), vec!["Autostart off."]);
    assert!(h.run_key.is_none());
}

/// The detached start works with a real (harmless, short-lived) program
/// and returns without waiting for it.
#[cfg(windows)]
#[test]
fn the_detached_start_launches_a_process_without_inheriting_handles() {
    let root = std::env::var("SystemRoot").expect("SystemRoot");
    let exe = PathBuf::from(root).join(r"System32\hostname.exe");
    assert!(exe.is_file());
    spawn_detached_windows(&exe).expect("start");
    assert!(spawn_detached_windows(Path::new(r"C:\no\such\crabfarmd.exe")).is_err());
}

#[test]
fn a_process_only_data_directory_has_no_autostart() {
    use std::ffi::OsStr;
    #[cfg(windows)]
    let autostart_covers_data_dir = |home| autostart_homes_match(home, None);
    assert!(autostart_covers_data_dir(None));
    assert!(autostart_covers_data_dir(Some(OsStr::new(""))));
    assert!(!autostart_covers_data_dir(Some(OsStr::new(
        "/tmp/second-node"
    ))));
}

#[test]
fn macos_plist_runs_at_load_and_restarts_only_after_a_crash() {
    let p = plist(Path::new("/Users/me/.local/bin/crabfarmd"), Path::new("/d"));
    assert!(p.contains("<key>Label</key>\n    <string>dev.tanynguyen97.crabfarm</string>"));
    assert!(p.contains("<string>/Users/me/.local/bin/crabfarmd</string>"));
    assert!(p.contains("<key>RunAtLoad</key>\n    <true/>"));
    assert!(p.contains("<key>SuccessfulExit</key>\n        <false/>"));
    // A path with markup characters cannot break out of the string.
    let p = plist(Path::new("/a&b/<x>"), Path::new("/d"));
    assert!(p.contains("/a&amp;b/&lt;x&gt;"));
}

#[test]
fn macos_install_bootstraps_into_the_gui_domain() {
    let t = target(Os::MacOs);
    let mut h = Fake::default();
    install(&mut h, &t).unwrap();
    let plist_path = "/home/u/Library/LaunchAgents/dev.tanynguyen97.crabfarm.plist";
    assert!(h.files.contains_key(Path::new(plist_path)));
    assert_eq!(
        h.commands,
        vec![
            "launchctl bootout gui/501/dev.tanynguyen97.crabfarm".to_string(),
            format!("launchctl bootstrap gui/501 {}", t.plist_path().display()),
        ]
    );
    h.commands.clear();
    uninstall(&mut h, &t).unwrap();
    assert_eq!(
        h.commands,
        vec!["launchctl bootout gui/501/dev.tanynguyen97.crabfarm"]
    );
    assert!(h.files.is_empty());
}

#[test]
fn macos_bootstrap_failure_is_reported() {
    let mut h = Fake {
        fail_command: Some("bootstrap"),
        ..Default::default()
    };
    assert!(install(&mut h, &target(Os::MacOs)).is_err());
}

#[test]
fn linux_unit_restarts_on_failure_and_installs_for_the_default_target() {
    let u = systemd_unit(Path::new("/home/u/.local/bin/crabfarmd"));
    assert!(u.contains("ExecStart=\"/home/u/.local/bin/crabfarmd\"\n"));
    assert!(u.contains("Restart=on-failure\n"));
    assert!(u.contains("WantedBy=default.target\n"));
    assert!(systemd_unit(Path::new("/a%b")).contains("/a%%b"));
}

#[test]
fn linux_install_and_uninstall_use_systemctl_user() {
    let t = target(Os::Linux);
    let mut h = Fake::default();
    install(&mut h, &t).unwrap();
    assert!(
        h.files
            .contains_key(Path::new("/home/u/.config/systemd/user/crabfarm.service"))
    );
    assert_eq!(
        h.commands,
        vec![
            "systemctl --user daemon-reload",
            "systemctl --user enable --now crabfarm.service"
        ]
    );
    h.commands.clear();
    uninstall(&mut h, &t).unwrap();
    assert_eq!(
        h.commands,
        vec![
            "systemctl --user disable --now crabfarm.service",
            "systemctl --user daemon-reload"
        ]
    );
    assert!(h.files.is_empty());
}

#[test]
fn a_node_that_left_for_lack_of_a_farm_is_started_after_setup_on_windows() {
    let t = target(Os::Windows);
    let mut h = Fake::default();
    // Autostart off: the user did not ask for a background node.
    assert!(start_after_setup(&mut h, &t).unwrap().is_none());
    install(&mut h, &t).unwrap();
    h.running = false; // it exited: no farm yet
    h.started.clear();
    assert!(start_after_setup(&mut h, &t).unwrap().is_some());
    assert_eq!(h.started.len(), 1);
    // Autostart points at another install: not ours to start.
    let mut other = t.clone();
    other.daemon = PathBuf::from("/elsewhere/crabfarmd");
    h.running = false;
    assert!(start_after_setup(&mut h, &other).unwrap().is_none());
    h.running = true;
    // Already running: nothing to do. Other systems restart by themselves.
    assert!(start_after_setup(&mut h, &t).unwrap().is_none());
    assert!(
        start_after_setup(&mut Fake::default(), &target(Os::Linux))
            .unwrap()
            .is_none()
    );
}

#[test]
fn status_flags_an_entry_for_another_install() {
    let t = target(Os::Linux);
    let mut h = Fake::default();
    install(&mut h, &t).unwrap();
    assert!(!status(&h, &t).unwrap().stale);
    let mut moved = t.clone();
    moved.daemon = PathBuf::from("/elsewhere/crabfarmd");
    assert!(status(&h, &moved).unwrap().stale);
}

#[test]
fn a_windows_install_from_before_the_tray_entry_still_reads_as_on() {
    // Every install made before the tray companion wrote its own Run value has
    // only the node entry; sign-in startup is still on, not silently "off".
    let t = target(Os::Windows);
    let h = Fake {
        run_key: Some(run_value(&t.daemon)),
        ..Default::default()
    };
    let on = status(&h, &t).unwrap();
    assert!(on.autostart);
    assert!(!on.stale);
    // A leftover tray entry for another install is reported, not treated as on.
    let leftover = Fake {
        run_key: Some(run_value(&t.daemon)),
        ui_run_key: Some(r"c:\elsewhere\crabfarm-ui.exe".into()),
        ..Default::default()
    };
    assert!(status(&leftover, &t).unwrap().stale);
}

#[cfg(windows)]
#[test]
fn persistent_windows_data_home_is_covered_by_sign_in_startup() {
    let home = std::env::temp_dir().join("crabfarm-login-home");
    assert!(autostart_homes_match(
        Some(home.as_os_str()),
        Some(home.as_os_str())
    ));
    assert!(!autostart_homes_match(Some(home.as_os_str()), None));
    assert!(!autostart_homes_match(None, Some(home.as_os_str())));
    assert!(!autostart_homes_match(
        Some(home.join("temporary-node").as_os_str()),
        Some(home.as_os_str()),
    ));
}

#[cfg(windows)]
#[test]
fn startup_home_comparison_accepts_default_and_equivalent_absolute_paths() {
    use std::ffi::OsStr;
    let default = directories::ProjectDirs::from("dev", "tanynguyen97", "crabfarm").unwrap();
    assert!(autostart_homes_match(None, None));
    assert!(autostart_homes_match(Some(OsStr::new("")), None));
    assert!(autostart_homes_match(
        Some(default.data_dir().as_os_str()),
        None
    ));
    assert!(autostart_homes_match(
        Some(OsStr::new(r"C:\Farm Data\Node\\")),
        Some(OsStr::new(r"c:\farm data\node")),
    ));
    assert!(!autostart_homes_match(
        Some(OsStr::new("relative-node")),
        Some(OsStr::new("relative-node")),
    ));
}

#[test]
fn confirmed_startup_disable_removes_another_installs_entry_without_stopping_node() {
    let t = target(Os::Windows);
    let mut h = Fake {
        run_key: Some(run_value(Path::new(r"D:\elsewhere\crabfarmd.exe"))),
        running: true,
        ..Default::default()
    };
    set_autostart(&mut h, &t, false).unwrap();
    assert!(!status(&h, &t).unwrap().autostart);
    assert!(h.running);
    assert!(h.started.is_empty());
    assert!(h.commands.is_empty());
    set_autostart(&mut h, &t, false).unwrap();
}

#[test]
fn confirmed_startup_reports_failure_if_the_entry_remains_enabled() {
    let t = target(Os::Windows);
    let mut h = Fake {
        run_key: Some(run_value(&t.daemon)),
        retain_run_key: true,
        ..Default::default()
    };
    assert!(set_autostart(&mut h, &t, false).is_err());
    assert!(status(&h, &t).unwrap().autostart);
}

#[test]
fn confirmed_startup_verifies_enable_and_disable_on_every_platform() {
    for os in [Os::Windows, Os::MacOs, Os::Linux] {
        let t = target(os);
        let mut h = Fake::default();
        set_autostart(&mut h, &t, true).unwrap();
        assert!(status(&h, &t).unwrap().autostart);
        set_autostart(&mut h, &t, false).unwrap();
        assert!(!status(&h, &t).unwrap().autostart);
    }
}
