# Field notes: promoting the local release install on Windows

This is a record of one real deployment, kept because copying the four release
binaries into `release\` does not install them or change what starts at sign-in.
It is not a specification: where this file and `DESIGN.md` disagree, `DESIGN.md`
is right and this file is stale. See
[RELEASING.md](RELEASING.md#local-release-builds-on-the-owner-windows-pc) for
building the binaries themselves.

On the owner PC the release destination is `O:\CodingRepos\crabfarm\release\`
in the `main` checkout. `/release/` is gitignored. Promotion is two explicit
commands from that directory:

```powershell
cd O:\CodingRepos\crabfarm\release
.\crabfarm.exe --version          # confirm the intended version first
.\crabfarm.exe path add           # this folder to the front of the user PATH
.\crabfarm.exe service install    # autostart -> this folder's crabfarmd.exe
.\crabfarm.exe service status     # expect: autostart: on, node: running
```

Open a new terminal afterwards and verify that the name and the install agree:

```powershell
(Get-Command crabfarm).Source     # expect O:\CodingRepos\crabfarm\release\crabfarm.exe
crabfarm --version                # expect the release version
crabfarm doctor
```

What the commands change:

- `path add` moves `O:\CodingRepos\crabfarm\release` to the front of the user
  `Path`. Existing terminals keep their old environment, so they still resolve
  the previous install until reopened.
- `service install` turns per-user autostart on and writes
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\crabfarm` as
  `"O:\CodingRepos\crabfarm\release\crabfarmd.exe"`. It starts the node if none
  is running; if a node from another install is running it may be restarted
  from the promoted one.
- Both change persistent per-user state. Run them deliberately; ordinary builds
  and copying the four executables must not do either (P2).
- The node keeps the configured data directory. On this PC that is
  `CRABFARM_HOME=O:\CodingCache\crabfarm`, so the farm identity, peers and
  counters carry over and the peer reconnects after the restart.
- `doctor` can still warn that the checkout's `.cargo\config.toml` names the
  self-host wrapper at
  `O:\CodingCache\crabfarm-selfhost\debug\crabfarm.exe`. That is the
  machine-local wrapper, not an install to promote; only the PATH warning about
  another `crabfarm` install should disappear in a new terminal.

The `release\` folder must contain all four executables together:
`crabfarm.exe`, `crabfarmd.exe`, `cargo-crabfarm.exe` and `crabfarm-ui.exe`.
Only the node autostarts; the UI is launched separately when wanted.

## Session record: 2026-12-03 on `acer-nitro-5`

The machine was running `crabfarmd.exe` 1.0.2 from a
`.dev\build-watch\snapshots\...` output directory. User `PATH` resolved
`crabfarm` to the 1.0.0-rc.9 install under
`C:\Users\admib\AppData\Local\Programs\crabfarm`, and autostart pointed at that
install's `crabfarmd.exe`. The `release\` folder held 1.0.3.

Done in that session:

1. Stopped the old node with `.\crabfarm.exe node --stop` (clean shutdown, not a
   process kill).
2. Started `.\crabfarmd.exe` from `release\` with the existing
   `CRABFARM_HOME`, then confirmed `crabfarm status`: node `acer-nitro-5`,
   peer `legion-5-pro` online.
3. Launched `.\crabfarm-ui.exe` from `release\`. The UI does not implement
   `--help` or `--version`; those flags start a normal window, so do not probe
   it that way.
4. Ran `.\crabfarm.exe path add`; it reported that an earlier entry held another
   crabfarm.
5. Ran `.\crabfarm.exe service install`; autostart was rewritten to
   `"O:\CodingRepos\crabfarm\release\crabfarmd.exe"` and the node was restarted
   from `release\` (PID 11516 -> 23784).
6. Verified in a fresh environment: `crabfarm` resolved to
   `O:\CodingRepos\crabfarm\release\crabfarm.exe`, version 1.0.3;
   `service status` showed `autostart: on` and `node: running`; the peer was
   online again.

Not done: tagging, pushing, uninstalling the old installs, or changing
`CRABFARM_HOME`. The old build-watch snapshot and the rc.9 tree under
`AppData\Local\Programs\crabfarm` were left in place but are no longer on the
user PATH or referenced by autostart. If the rc.9 `uninstall.exe` is run, check
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\crabfarm` afterwards: an
uninstaller can remove the shared value, in which case re-run
`.\crabfarm.exe service install` from `release\`.
